//! Undoes predictors, which replace samples by the difference to their neighbors before compression.

use super::Output;
use crate::error::{Error, Result};

/// How samples are laid out.
pub struct Params {
    pub predictor: i64,
    pub colors: usize,
    pub bits: usize,
    pub columns: usize,
}

pub fn undo(output: Output, params: &Params) -> Result<Output> {
    let &Params { predictor, colors, bits, columns } = params;
    if !matches!(predictor, 2 | 10..=15) {
        return Ok(output);
    }
    let is_known = matches!(bits, 1 | 2 | 4 | 8 | 16) && (1..=64).contains(&colors);
    if !is_known || columns == 0 || columns >= 1 << 32 {
        return Err(Error::Invalid("predictor"));
    }
    let stride = (columns * colors * bits).div_ceil(8);
    match predictor {
        2 => Ok(Output { data: tiff(output.data, params, stride), ..output }),
        _ => Ok(png(output, (colors * bits).div_ceil(8), stride)),
    }
}

fn tiff(mut data: Vec<u8>, params: &Params, stride: usize) -> Vec<u8> {
    let &Params { colors, bits, columns, .. } = params;
    for row in data.chunks_mut(stride) {
        match bits {
            8 => {
                for i in colors..row.len() {
                    row[i] = row[i].wrapping_add(row[i - colors]);
                }
            }
            16 => {
                let samples = row.as_chunks_mut::<2>().0;
                for i in colors..samples.len() {
                    let before = u16::from_be_bytes(samples[i - colors]);
                    let sum = u16::from_be_bytes(samples[i]).wrapping_add(before);
                    samples[i] = sum.to_be_bytes();
                }
            }
            _ => {
                let mask = (1 << bits) - 1;
                let shift = |i: usize| 8 - bits - i * bits % 8;
                for i in colors..(columns * colors).min(row.len() * 8 / bits) {
                    let before = row[(i - colors) * bits / 8] >> shift(i - colors) & mask;
                    let byte = &mut row[i * bits / 8];
                    let sum = (*byte >> shift(i) & mask).wrapping_add(before) & mask;
                    *byte = *byte & !(mask << shift(i)) | sum << shift(i);
                }
            }
        }
    }
    data
}

/// `size` is the number of bytes per pixel, at least one.
fn png(output: Output, size: usize, stride: usize) -> Output {
    let mut is_damaged = output.is_damaged;
    let mut out: Vec<u8> = Vec::with_capacity(output.data.len());
    for part in output.data.chunks(stride + 1) {
        let (&filter, row) = part.split_first().unwrap_or((&0, &[]));
        let start = out.len();
        out.extend_from_slice(row);
        let (before, row) = out.split_at_mut(start);
        let above = before.len().checked_sub(stride).map(|at| &before[at..]);
        let above = |i: usize| above.map_or(0, |above| above[i]);
        match filter {
            0 => {}
            1 => {
                for i in size..row.len() {
                    row[i] = row[i].wrapping_add(row[i - size]);
                }
            }
            2 => row.iter_mut().enumerate().for_each(|(i, b)| *b = b.wrapping_add(above(i))),
            3 => {
                for i in 0..row.len() {
                    let left = if i < size { 0 } else { row[i - size] };
                    let average = (u16::from(left) + u16::from(above(i))) / 2;
                    row[i] = row[i].wrapping_add(average as u8);
                }
            }
            4 => {
                for i in 0..row.len() {
                    let (left, corner) =
                        if i < size { (0, 0) } else { (row[i - size], above(i - size)) };
                    row[i] = row[i].wrapping_add(paeth(left, above(i), corner));
                }
            }
            _ => is_damaged = true,
        }
    }
    Output { data: out, is_damaged }
}

fn paeth(left: u8, above: u8, corner: u8) -> u8 {
    let (a, b, c) = (i16::from(left), i16::from(above), i16::from(corner));
    let (to_a, to_b, to_c) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
    if to_a <= to_b && to_a <= to_c {
        left
    } else if to_b <= to_c {
        above
    } else {
        corner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(params: Params, data: &[u8], expected: &[u8]) {
        let output = Output { data: data.to_vec(), is_damaged: false };
        assert_eq!(undo(output, &params).unwrap().data, expected);
    }

    #[test]
    fn png_filters() {
        let params = Params { predictor: 15, colors: 1, bits: 8, columns: 3 };
        let data = [1, 1, 1, 1, 2, 1, 1, 1, 3, 1, 1, 1, 4, 1, 1, 1, 0, 9, 9];
        check(params, &data, &[1, 2, 3, 2, 3, 4, 2, 3, 4, 3, 4, 5, 9, 9]);
    }

    #[test]
    fn damaged_sizes() {
        for (colors, bits, columns) in
            [(usize::MAX, 8, 1), (1, 7, 1), (1, 8, usize::MAX), (0, 8, 1)]
        {
            let output = Output { data: vec![0; 9], is_damaged: false };
            assert!(undo(output, &Params { predictor: 12, colors, bits, columns }).is_err());
        }
    }

    #[test]
    fn tiff_differences() {
        let params = |colors, bits, columns| Params { predictor: 2, colors, bits, columns };
        check(params(3, 8, 2), &[1, 2, 3, 1, 1, 255], &[1, 2, 3, 2, 3, 2]);
        check(params(1, 16, 2), &[0, 255, 0, 1], &[0, 255, 1, 0]);
        check(params(1, 4, 3), &[0x1f, 0x20], &[0x10, 0x20]);
        check(params(1, 1, 8), &[0b1010_0001], &[0b1100_0001]);
    }
}
