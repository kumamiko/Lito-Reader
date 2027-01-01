// Optional. Run in the project root with Inkscape on PATH.
// rustc --edition 2024 scripts/icons.rs -o target/icons && target/icons
use std::fs;
use std::io::Write;
use std::process::{Command, Stdio};

fn export(source: &str, n: u32) -> Vec<u8> {
    // Snap the three rules to the centres of device pixels at small scales.
    // Keep the book outline and the original SVG untouched.
    let svg = if n <= 24 {
        let unit = 80. / n as f64;
        let snap = |x: f64| ((x / unit - 0.5).round() + 0.5) * unit;
        let rules = [22., 31., 40.].map(snap);
        let path: String = rules
            .iter()
            .zip([56., 56., 48.])
            .map(|(y, end)| format!("M{} {y}H{}", snap(31.), snap(end)))
            .collect();
        source
            .replace("M31 22H56M31 31H56M31 40H48", &path)
            .replace("stroke-width=\"3\"", &format!("stroke-width=\"{unit}\""))
    } else {
        source.to_owned()
    };
    let mut child = Command::new("inkscape")
        .args([
            "--pipe",
            "--export-type=png",
            "--export-filename=-",
            "--export-png-color-mode=RGBA_8",
        ])
        .arg(format!("--export-width={n}"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("Inkscape");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(svg.as_bytes())
        .unwrap();
    let res = child.wait_with_output().unwrap();
    assert!(res.status.success());
    let png = res.stdout;
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(&png[16..20], &n.to_be_bytes());
    assert_eq!(&png[20..24], &n.to_be_bytes());
    assert_eq!(&png[24..26], &[8, 6]);
    png
}

fn main() {
    let source = fs::read_to_string("assets/logo.svg").unwrap();
    let sizes = [
        256, 128, 96, 80, 72, 64, 60, 56, 48, 44, 40, 36, 32, 30, 28, 24, 20, 16,
    ];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut data = Vec::new();
    let mut logo = Vec::new();
    for n in sizes {
        let png = export(&source, n);
        if n == 96 {
            logo = png.clone();
        }
        ico.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(((6 + 16 * sizes.len() + data.len()) as u32).to_le_bytes());
        data.extend(png);
    }
    ico.extend(data);
    fs::write("assets/reader.ico", ico).unwrap();
    fs::write("assets/logo.png", logo).unwrap();
}
