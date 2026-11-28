//! A probe for M4, not kept: whether an indexed PNG can be written with OpenCV alone, and read back.
use opencv::{core::{Mat, Vector}, imgcodecs, prelude::VectorToVec};
use sprite_core::SheetImage;

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let odd = crc & 1;
            crc >>= 1;
            if odd != 0 {
                crc ^= 0xEDB8_8320;
            }
        }
    }
    !crc
}

#[test]
fn probe() {
    // 4 x 2: three colours and a transparent pixel, repeated.
    let (w, h) = (4i32, 2i32);
    let indices: Vec<u8> = vec![0, 1, 2, 3, 3, 2, 1, 0];
    let view = Mat::new_rows_cols_with_bytes::<u8>(h, w, &indices).expect("a mat");
    let mut buf = Vector::new();
    let ok = imgcodecs::imencode(".png", &view, &mut buf, &Vector::new()).expect("encode");
    assert!(ok);
    let png = buf.to_vec();
    println!("greyscale png: {} bytes; head {:02x?}", png.len(), &png[..48]);
    assert_eq!(&png[12..16], b"IHDR");
    println!("bit depth {}, colour type {}", png[24], png[25]);

    // Splice in a palette.
    let mut out = Vec::with_capacity(png.len() + 64);
    out.extend_from_slice(&png[..25]);
    out.push(3);
    out.extend_from_slice(&png[26..33]);
    let crc = crc32(&out[12..29]);
    out[29..33].copy_from_slice(&crc.to_be_bytes());
    let colours: [[u8; 3]; 4] = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [0, 0, 0]];
    let mut plte = Vec::new();
    for colour in colours {
        plte.extend_from_slice(&colour);
    }
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    };
    chunk(b"PLTE", &plte);
    // The fourth entry, the transparent one: black, alpha 0; the others opaque.
    let trns = [255u8, 255, 255, 0];
    chunk(b"tRNS", &trns);
    out.extend_from_slice(&png[33..]);

    let path = std::env::temp_dir().join("sprite-m4-probe.png");
    std::fs::write(&path, &out).expect("write");
    let back = SheetImage::load(&path).expect("read back");
    for y in 0..back.h {
        for x in 0..back.w {
            print!("{:?} ", back.pixel(x, y));
        }
        println!();
    }
}
