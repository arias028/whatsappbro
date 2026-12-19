use super::*;

#[test]
fn a_native_png_keeps_dimensions_alpha_and_pixels() {
    let pixels = vec![17, 34, 51, 255, 90, 80, 70, 64];
    let image = image::RgbaImage::from_raw(2, 1, pixels.clone()).unwrap();
    let mut encoded = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut encoded, image::ImageFormat::Png)
        .unwrap();
    assert_eq!(
        native_clipboard_image(encoded.get_ref()).unwrap(),
        (2, 1, pixels)
    );
    assert!(native_clipboard_image(b"not a PNG").is_err());
}

#[test]
fn native_file_uris_decode_escaped_names_and_keep_file_precedence() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("clipboard photo ✓.png");
    std::fs::write(&path, b"fixture").unwrap();
    let uri = reqwest::Url::from_file_path(&path).unwrap();
    let bytes = format!(
        "# copied files\r\n{uri}\r\n\r\nhttps://example.com/image.png\r\nfile://remote/share/image.png\r\n"
    );
    let contents = clipboard_contents(
        || native_clipboard_files(bytes.as_bytes()),
        || panic!("a copied file must win over its offered icon"),
    )
    .unwrap();
    assert!(matches!(contents, ClipboardPaste::Files(paths) if paths == [path]));
    assert!(native_clipboard_files(b"\xff").is_err());
}
