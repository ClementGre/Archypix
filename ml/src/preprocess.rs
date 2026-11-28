//! Decode, EXIF orientation, resize / normalise and 5-point face alignment (§4.4).

use crate::{MlError, Result};
use fast_image_resize::images::Image;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::metadata::Orientation;
use image::{DynamicImage, Rgb, RgbImage};

/// ArcFace's 112×112 landmark template, in [`crate::Detection::landmarks`] order.
pub const ARCFACE_TEMPLATE: [[f32; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];
pub const ALIGNED_SIZE: u32 = 112;

pub fn decode(bytes: &[u8]) -> Result<RgbImage> {
    image::load_from_memory(bytes)
        .map(|i| i.to_rgb8())
        .map_err(|e| MlError::Decode(e.to_string()))
}

/// Rotate / flip a raw-pixel image upright. Unknown values are treated as 1.
pub fn orient(img: RgbImage, orientation: u8) -> RgbImage {
    match Orientation::from_exif(orientation) {
        Some(o) if o != Orientation::NoTransforms => {
            let mut d = DynamicImage::ImageRgb8(img);
            d.apply_orientation(o);
            d.into_rgb8()
        }
        _ => img,
    }
}

/// Map a normalised point of the upright image back to the raw (stored) frame.
pub fn point_to_raw([x, y]: [f32; 2], orientation: u8) -> [f32; 2] {
    match orientation {
        2 => [1.0 - x, y],
        3 => [1.0 - x, 1.0 - y],
        4 => [x, 1.0 - y],
        5 => [y, x],
        6 => [y, 1.0 - x],
        7 => [1.0 - y, 1.0 - x],
        8 => [1.0 - y, x],
        _ => [x, y],
    }
}

/// Map a normalised upright `[x, y, w, h]` box to the raw frame.
pub fn box_to_raw([x, y, w, h]: [f32; 4], orientation: u8) -> [f32; 4] {
    let [ax, ay] = point_to_raw([x, y], orientation);
    let [bx, by] = point_to_raw([x + w, y + h], orientation);
    [ax.min(bx), ay.min(by), (ax - bx).abs(), (ay - by).abs()]
}

/// Bilinear (antialiased, Pillow-equivalent) resize to exactly `w`×`h`.
pub fn resize(img: &RgbImage, w: u32, h: u32) -> RgbImage {
    if img.dimensions() == (w, h) {
        return img.clone();
    }
    let src = Image::from_vec_u8(
        img.width(),
        img.height(),
        img.as_raw().clone(),
        PixelType::U8x3,
    )
    .expect("RgbImage buffer matches its dimensions");
    let mut dst = Image::new(w, h, PixelType::U8x3);
    Resizer::new()
        .resize(
            &src,
            &mut dst,
            &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Bilinear)),
        )
        .expect("same pixel type");
    RgbImage::from_raw(w, h, dst.into_vec()).expect("resized buffer matches its dimensions")
}

/// Planar `[3, h, w]` floats. `signed` → RGB in [-1, 1] (SigLIP, ArcFace); otherwise raw BGR
/// 0–255 (YuNet).
pub fn to_nchw(img: &RgbImage, signed: bool) -> Vec<f32> {
    let plane = (img.width() * img.height()) as usize;
    let mut out = vec![0f32; 3 * plane];
    for (i, Rgb(px)) in img.pixels().enumerate() {
        for c in 0..3 {
            let (dst, v) = if signed {
                (c, px[c] as f32 / 127.5 - 1.0)
            } else {
                (2 - c, px[c] as f32)
            };
            out[dst * plane + i] = v;
        }
    }
    out
}

pub fn l2_normalize(mut v: Vec<f32>) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 {
        v.iter_mut().for_each(|x| *x /= n);
    }
    v
}

/// Least-squares similarity (rotation + uniform scale + translation) taking `src` onto `dst`:
/// `[a, b, tx, ty]` with `x' = a·x − b·y + tx`, `y' = b·x + a·y + ty`.
pub fn similarity(src: &[[f32; 2]; 5], dst: &[[f32; 2]; 5]) -> [f32; 4] {
    let mean = |p: &[[f32; 2]; 5]| {
        let s = p.iter().fold([0f32; 2], |a, q| [a[0] + q[0], a[1] + q[1]]);
        [s[0] / 5.0, s[1] / 5.0]
    };
    let (ms, md) = (mean(src), mean(dst));
    let (mut num_a, mut num_b, mut den) = (0f32, 0f32, 0f32);
    for (s, d) in src.iter().zip(dst) {
        let (sx, sy) = (s[0] - ms[0], s[1] - ms[1]);
        let (dx, dy) = (d[0] - md[0], d[1] - md[1]);
        num_a += sx * dx + sy * dy;
        num_b += sx * dy - sy * dx;
        den += sx * sx + sy * sy;
    }
    let (a, b) = if den > 0.0 {
        (num_a / den, num_b / den)
    } else {
        (1.0, 0.0)
    };
    [
        a,
        b,
        md[0] - (a * ms[0] - b * ms[1]),
        md[1] - (b * ms[0] + a * ms[1]),
    ]
}

/// Warp the face onto the 112×112 ArcFace template (bilinear sampling, black outside).
pub fn align_face(img: &RgbImage, landmarks: &[[f32; 2]; 5]) -> RgbImage {
    let [a, b, tx, ty] = similarity(landmarks, &ARCFACE_TEMPLATE);
    let det = a * a + b * b;
    let (w, h) = (img.width() as i64, img.height() as i64);
    let px = |x: i64, y: i64| -> [f32; 3] {
        if x < 0 || y < 0 || x >= w || y >= h {
            return [0.0; 3];
        }
        let p = img.get_pixel(x as u32, y as u32).0;
        [p[0] as f32, p[1] as f32, p[2] as f32]
    };
    RgbImage::from_fn(ALIGNED_SIZE, ALIGNED_SIZE, |u, v| {
        if det == 0.0 {
            return Rgb([0, 0, 0]);
        }
        // Inverse transform: template pixel centre → source position.
        let (du, dv) = (u as f32 - tx, v as f32 - ty);
        let sx = (a * du + b * dv) / det;
        let sy = (-b * du + a * dv) / det;
        let (x0, y0) = (sx.floor(), sy.floor());
        let (fx, fy) = (sx - x0, sy - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let (p00, p10, p01, p11) = (
            px(x0, y0),
            px(x0 + 1, y0),
            px(x0, y0 + 1),
            px(x0 + 1, y0 + 1),
        );
        let mut out = [0u8; 3];
        for c in 0..3 {
            let top = p00[c] * (1.0 - fx) + p10[c] * fx;
            let bottom = p01[c] * (1.0 - fx) + p11[c] * fx;
            out[c] = (top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0) as u8;
        }
        Rgb(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `point_to_raw` must invert the image crate's own orientation transform, pixel for pixel.
    #[test]
    fn point_to_raw_inverts_orient() {
        let (w, h) = (40u32, 20u32);
        let (mx, my) = (7u32, 3u32);
        for o in 1..=8u8 {
            let mut raw = RgbImage::new(w, h);
            raw.put_pixel(mx, my, Rgb([255, 255, 255]));
            let up = orient(raw, o);
            let (ux, uy) = up
                .enumerate_pixels()
                .find(|(_, _, p)| p.0[0] == 255)
                .map(|(x, y, _)| (x, y))
                .unwrap();
            // Pixel centres, normalised.
            let c = [
                (ux as f32 + 0.5) / up.width() as f32,
                (uy as f32 + 0.5) / up.height() as f32,
            ];
            let [rx, ry] = point_to_raw(c, o);
            let want = [(mx as f32 + 0.5) / w as f32, (my as f32 + 0.5) / h as f32];
            assert!(
                (rx - want[0]).abs() < 1e-6 && (ry - want[1]).abs() < 1e-6,
                "o={o}"
            );
        }
    }

    #[test]
    fn box_round_trips_through_every_orientation() {
        let raw_box = [0.1f32, 0.2, 0.3, 0.4];
        for o in 1..=8u8 {
            // Forward map (raw → upright) for a box is the inverse of `box_to_raw`; find the
            // upright box by mapping the raw corners with the inverse orientation.
            let inverse = match o {
                6 => 8,
                8 => 6,
                other => other,
            };
            let upright = box_to_raw(raw_box, inverse);
            let back = box_to_raw(upright, o);
            for (a, b) in back.iter().zip(raw_box) {
                assert!((a - b).abs() < 1e-6, "o={o}: {back:?}");
            }
        }
    }

    #[test]
    fn alignment_is_112_and_identity_on_the_template() {
        let img = RgbImage::from_fn(112, 112, |x, y| Rgb([x as u8, y as u8, 0]));
        let out = align_face(&img, &ARCFACE_TEMPLATE);
        assert_eq!(out.dimensions(), (112, 112));
        assert_eq!(out.get_pixel(60, 30), img.get_pixel(60, 30));

        // A face at twice the scale, shifted: the warp undoes both.
        let t = ARCFACE_TEMPLATE.map(|[x, y]| [2.0 * x + 10.0, 2.0 * y + 5.0]);
        let [a, b, tx, ty] = similarity(&t, &ARCFACE_TEMPLATE);
        assert!((a - 0.5).abs() < 1e-5 && b.abs() < 1e-5);
        assert!((tx + 5.0).abs() < 1e-3 && (ty + 2.5).abs() < 1e-3);
    }

    #[test]
    fn nchw_layouts() {
        let img = RgbImage::from_pixel(2, 1, Rgb([255, 0, 51]));
        let signed = to_nchw(&img, true);
        for (a, b) in signed.iter().zip([1.0, 1.0, -1.0, -1.0, -0.6, -0.6]) {
            assert!((a - b).abs() < 1e-6, "{signed:?}");
        }
        assert_eq!(to_nchw(&img, false), [51.0, 51.0, 0.0, 0.0, 255.0, 255.0]);
    }

    #[test]
    fn resize_is_exact() {
        let img = RgbImage::from_pixel(300, 200, Rgb([10, 20, 30]));
        let out = resize(&img, 256, 256);
        assert_eq!(out.dimensions(), (256, 256));
        assert_eq!(out.get_pixel(100, 100), &Rgb([10, 20, 30]));
    }
}
