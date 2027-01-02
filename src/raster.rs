//! A page tile is produced on the document thread and evicted on the UI thread.
//! Keep small fragments on the heap, but release multi-megabyte buffers directly
//! to the OS on eviction. Anonymous mappings have no backing file in the book
//! directory. The renderer writes into the final buffer without a second copy.
use memmap2::MmapMut;

pub struct Raster {
    width: u16,
    height: u16,
    storage: Storage,
}

enum Storage {
    Heap(Vec<u8>),
    Pages(MmapMut),
}

impl Raster {
    pub fn new(width: u16, height: u16) -> Self {
        let bytes = usize::from(width) * usize::from(height) * 4;
        let storage = if bytes >= 512 * 1024
            && let Ok(map) = MmapMut::map_anon(bytes)
        {
            Storage::Pages(map)
        } else {
            Storage::Heap(vec![0; bytes])
        };
        Self {
            width,
            height,
            storage,
        }
    }

    pub fn width(&self) -> u16 {
        self.width
    }
    pub fn height(&self) -> u16 {
        self.height
    }
    pub fn pixels(&self) -> &[u8] {
        match &self.storage {
            Storage::Heap(bytes) => bytes,
            Storage::Pages(map) => map,
        }
    }
    pub fn pixels_mut(&mut self) -> &mut [u8] {
        match &mut self.storage {
            Storage::Heap(bytes) => bytes,
            Storage::Pages(map) => map,
        }
    }
    pub fn target(&mut self) -> hayro::vello_cpu::PixmapMut<'_> {
        hayro::vello_cpu::PixmapMut::new(self.width, self.height, self.pixels_mut())
            .expect("tile storage matches the requested dimensions")
    }
}

#[cfg(test)]
#[test]
fn small_and_large_tiles_share_one_buffer_from_worker_to_reader() {
    for (w, h) in [(7u16, 13u16), (1024, 864)] {
        let (pixels, address) = std::thread::spawn(move || {
            let mut image = Raster::new(w, h);
            let bytes = image.pixels_mut();
            assert_eq!(bytes.len(), usize::from(w) * usize::from(h) * 4);
            let address = bytes.as_ptr() as usize;
            let mut target = image.target();
            assert_eq!(target.data_mut().as_ptr() as usize, address);
            target.data_mut()[0] = 37;
            *target.data_mut().last_mut().unwrap() = 201;
            (image, address)
        })
        .join()
        .unwrap();
        assert_eq!(pixels.pixels().as_ptr() as usize, address);
        assert_eq!(pixels.pixels()[0], 37);
        assert_eq!(pixels.pixels().last(), Some(&201));
    }
}
