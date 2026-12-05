use image::{
    codecs::jpeg::JpegEncoder, DynamicImage, ImageEncoder, Rgb, RgbImage, Rgba, RgbaImage,
};
use kitty_preview::pixels::{self, Format};

#[test]
fn sniffs_only_jpeg_and_png_magic() {
    assert_eq!(pixels::sniff(b"\xff\xd8\xff\xe1"), Some(Format::Jpeg));
    assert_eq!(pixels::sniff(b"\x89PNG\r\n\x1a\n"), Some(Format::Png));
    for bytes in [b"".as_slice(), b"\xff\xd8", b"\x89PNG", b"%PDF-1.7"] {
        assert_eq!(pixels::sniff(bytes), None);
        assert!(pixels::decode(bytes).is_err());
        assert!(pixels::dimensions(bytes).is_err());
    }
}

#[test]
fn decodes_jpeg_and_reports_dimensions_with_exif_rotation() {
    let source = RgbImage::from_fn(3, 2, |x, y| Rgb([(x * 80) as u8, (y * 130) as u8, 50]));
    let mut jpeg = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, 95);
    encoder
        .set_exif_metadata(
            b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec(),
        )
        .unwrap();
    encoder.encode_image(&source).unwrap();

    let raw = image::load_from_memory(&jpeg).unwrap();
    assert_eq!((raw.width(), raw.height()), (3, 2));
    assert_eq!(pixels::dimensions(&jpeg).unwrap(), (2, 3));
    assert_eq!(pixels::decode(&jpeg).unwrap(), raw.rotate90());
}

#[test]
fn decode_and_dimensions_enforce_input_and_pixel_limits() {
    let mut over_limit = vec![0; 128 * 1024 * 1024 + 1];
    over_limit[..3].copy_from_slice(b"\xff\xd8\xff");
    assert!(pixels::decode(&over_limit)
        .unwrap_err()
        .to_string()
        .contains("size limit"));
    assert!(pixels::dimensions(&over_limit)
        .unwrap_err()
        .to_string()
        .contains("size limit"));

    let mut jpeg = Vec::new();
    JpegEncoder::new(&mut jpeg)
        .encode_image(&RgbImage::new(3, 2))
        .unwrap();
    let sof = jpeg
        .windows(2)
        .position(|marker| marker == b"\xff\xc0")
        .unwrap();
    // Change only the SOF height and width: no large raster or valid entropy data is needed.
    jpeg[sof + 5..sof + 7].copy_from_slice(&8000u16.to_be_bytes());
    jpeg[sof + 7..sof + 9].copy_from_slice(&8001u16.to_be_bytes());
    assert!(pixels::decode(&jpeg)
        .unwrap_err()
        .to_string()
        .contains("pixel safety limit"));
    assert!(pixels::dimensions(&jpeg)
        .unwrap_err()
        .to_string()
        .contains("pixel safety limit"));
}

#[test]
fn crop_clamps_to_edge_and_rejects_empty_intersections() {
    let source = RgbaImage::from_fn(4, 3, |x, y| Rgba([x as u8, y as u8, 0, 255]));
    let img = source.clone().into();
    let cropped = pixels::crop(&img, 2, 1, u32::MAX, 3).unwrap().into_rgba8();
    assert_eq!(cropped.dimensions(), (2, 2));
    assert_eq!(cropped.get_pixel(0, 0), source.get_pixel(2, 1));
    assert_eq!(cropped.get_pixel(1, 1), source.get_pixel(3, 2));
    for (x, y, w, h) in [(4, 0, 1, 1), (0, 3, 1, 1), (0, 0, 0, 1), (0, 0, 1, 0)] {
        assert!(pixels::crop(&img, x, y, w, h).is_err());
    }
}

#[test]
fn resize_fits_both_orientations_without_upscaling() {
    for (source, expected) in [((12, 8), (6, 4)), ((8, 12), (4, 6)), ((1, 12), (1, 6))] {
        let img = RgbaImage::from_pixel(source.0, source.1, Rgba([11, 22, 33, 255])).into();
        let resized = pixels::resize_fit(img, 6).unwrap();
        assert_eq!((resized.width(), resized.height()), expected);
    }
    let img = DynamicImage::from(RgbImage::from_pixel(3, 2, Rgb([11, 22, 33])));
    assert_eq!(pixels::resize_fit(img.clone(), 10).unwrap(), img);
    assert!(pixels::resize_fit(img, 0).is_err());
    assert!(pixels::resize_fit(RgbaImage::new(0, 3).into(), 10).is_err());
}

#[test]
fn png_dimensions_do_not_decode_idat() {
    let mut png = pixels::encode_png(&RgbaImage::new(7, 3).into()).unwrap();
    let idat = png.windows(4).position(|chunk| chunk == b"IDAT").unwrap();
    // Keep the IDAT header but remove its compressed pixels.
    png.truncate(idat + 4);
    assert_eq!(pixels::dimensions(&png).unwrap(), (7, 3));
    assert!(pixels::decode(&png).is_err());
}

#[test]
fn png_and_jpeg_round_trip_dimensions() {
    let mut rgba = RgbaImage::from_pixel(7, 3, Rgba([11, 22, 33, 100])).into_raw();
    rgba.push(0); // ImageBuffer accepts spare storage; encoders must ignore it.
    let img = RgbaImage::from_raw(7, 3, rgba).unwrap().into();
    let png = pixels::encode_png(&img).unwrap();
    let jpeg = pixels::encode_jpeg(&img, 90).unwrap();
    assert_eq!(pixels::sniff(&png), Some(Format::Png));
    assert_eq!(pixels::sniff(&jpeg), Some(Format::Jpeg));
    assert_eq!(
        pixels::decode(&png).unwrap().into_rgba8(),
        RgbaImage::from_pixel(7, 3, Rgba([11, 22, 33, 100]))
    );
    assert!(!pixels::decode(&jpeg).unwrap().color().has_alpha());
    for encoded in [png, jpeg] {
        assert_eq!(pixels::dimensions(&encoded).unwrap(), (7, 3));
        let decoded = pixels::decode(&encoded).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (7, 3));
    }
}
