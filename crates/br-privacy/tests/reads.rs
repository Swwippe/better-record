//! Reads a picture of a made-up customer with what this system has.

#![allow(clippy::unwrap_used, reason = "a test")]

use br_privacy::{Kind, PrivacyError, Reader, find};

/// Its RGBA pixels, width and height.
fn picture() -> (Vec<u8>, u32, u32) {
    let png = png::Decoder::new(std::io::Cursor::new(include_bytes!("customer.png")));
    let mut png = png.read_info().unwrap();
    let mut rgb = vec![0; png.output_buffer_size().unwrap()];
    let info = png.next_frame(&mut rgb).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    let rgba = rgb.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]);
    (rgba.collect(), info.width, info.height)
}

#[test]
fn everything_private_is_found_where_it_is() {
    let reader = match Reader::new() {
        // Some computers have no language to read with.
        Err(PrivacyError::NoLanguage) => return,
        reader => reader.unwrap(),
    };
    let (rgba, width, height) = picture();
    let lines = reader.read(&rgba, width, height).unwrap();
    let mut found: Vec<_> = lines.iter().flat_map(|l| find(l)).collect();
    found.sort_by(|a, b| a.area.0[1].total_cmp(&b.area.0[1]));
    // A space more or less changes nothing to what is hidden.
    let plain = |t: &str| t.replace(' ', "");
    let texts: Vec<_> = found.iter().map(|h| (h.kind, plain(&h.text))).collect();
    assert_eq!(
        texts,
        [
            (Kind::Email, "jane.doe@example.com"),
            (Kind::Phone, "06 12 34 56 78"),
            (Kind::Card, "4242 4242 4242 4242"),
            (Kind::Account, "GB82 WEST 1234 5698 7654 32"),
            (Kind::Password, "hunter2-blue"),
        ]
        .map(|(kind, text)| (kind, plain(text))),
        "{lines:?}"
    );
    // The middle of each one, in pixels of the picture.
    let middles = [
        (492.0, 109.0),
        (431.0, 172.0),
        (477.0, 235.0),
        (539.0, 298.0),
        (557.0, 361.0),
    ];
    for (hit, (x, y)) in found.iter().zip(middles) {
        let [left, top, right, bottom] = hit.area.0;
        let (left, right) = (left * f64::from(width), right * f64::from(width));
        let (top, bottom) = (top * f64::from(height), bottom * f64::from(height));
        assert!(((left + right) / 2.0 - x).abs() < 12.0, "{hit:?}");
        assert!(
            ((top + bottom) / 2.0 - y).abs() < 12.0 && bottom - top < 60.0,
            "{hit:?}"
        );
    }
}
