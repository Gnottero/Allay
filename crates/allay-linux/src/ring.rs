//! A progress ring, drawn for the tray: no icon theme has one for every step.

use std::f64::consts::TAU;

const DONE: [u8; 3] = [0x2f, 0xb8, 0xe6];
const TO_DO: [u8; 3] = [0x80, 0x80, 0x80];
/// Points sampled along each side of a pixel, to smooth the edges.
const SAMPLES: u32 = 4;

/// A square of `size` pixels with `percent` of a ring filled, clockwise from the
/// top, as ARGB bytes.
pub fn ring(size: u32, percent: u8) -> Vec<u8> {
    let middle = f64::from(size) / 2.0;
    let (outer, inner) = (middle - 1.0, middle * 0.55);
    let done = f64::from(percent.min(100)) / 100.0;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut filled, mut empty) = (0, 0);
            for sample in 0..SAMPLES * SAMPLES {
                let at = |pixel: u32, step: u32| {
                    f64::from(pixel) + (f64::from(step) + 0.5) / f64::from(SAMPLES) - middle
                };
                let (dx, dy) = (at(x, sample % SAMPLES), at(y, sample / SAMPLES));
                if !(inner..=outer).contains(&dx.hypot(dy)) {
                    continue;
                }
                if dx.atan2(-dy).rem_euclid(TAU) < done * TAU {
                    filled += 1;
                } else {
                    empty += 1;
                }
            }
            let covered = filled + empty;
            let alpha = covered * 255 / (SAMPLES * SAMPLES);
            let colour = [0, 1, 2].map(|i| {
                let sum = u32::from(DONE[i]) * filled + u32::from(TO_DO[i]) * empty;
                sum.checked_div(covered).unwrap_or(0) as u8
            });
            pixels.push(alpha as u8);
            pixels.extend(colour);
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pixel in the ring to the right or left of the middle.
    fn side(pixels: &[u8], x: usize) -> &[u8] {
        let start = (11 * 22 + x) * 4;
        &pixels[start..start + 4]
    }

    #[test]
    fn fills_clockwise() {
        let (right, left) = (19, 2);
        let half = ring(22, 50);
        assert_eq!(half.len(), 22 * 22 * 4);
        assert_eq!(side(&half, right), [255, DONE[0], DONE[1], DONE[2]]);
        assert_eq!(side(&half, left), [255, TO_DO[0], TO_DO[1], TO_DO[2]]);
        assert_eq!(side(&ring(22, 0), right)[1..], TO_DO);
        assert_eq!(side(&ring(22, 100), left)[1..], DONE);
        // The middle and the corners stay clear.
        assert_eq!(side(&half, 11)[0], 0);
        assert_eq!(half[0], 0);
    }
}
