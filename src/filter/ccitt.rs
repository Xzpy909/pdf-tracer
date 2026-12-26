//! The filter `CCITTFaxDecode`: black and white images as fax machines send them (ITU-T T.4 and T.6).

use std::sync::LazyLock;

use super::{check_size, Output};
use crate::error::Result;

/// The codes for runs of 0 to 63 white pixels, and then of 64, 128 and so on up to 1728.
const WHITE: &str = "\
    00110101 000111 0111 1000 1011 1100 1110 1111 10011 10100 00111 01000 001000 000011 110100 \
    110101 101010 101011 0100111 0001100 0001000 0010111 0000011 0000100 0101000 0101011 0010011 \
    0100100 0011000 00000010 00000011 00011010 00011011 00010010 00010011 00010100 00010101 \
    00010110 00010111 00101000 00101001 00101010 00101011 00101100 00101101 00000100 00000101 \
    00001010 00001011 01010010 01010011 01010100 01010101 00100100 00100101 01011000 01011001 \
    01011010 01011011 01001010 01001011 00110010 00110011 00110100 11011 10010 010111 0110111 \
    00110110 00110111 01100100 01100101 01101000 01100111 011001100 011001101 011010010 011010011 \
    011010100 011010101 011010110 011010111 011011000 011011001 011011010 011011011 010011000 \
    010011001 010011010 011000 010011011";

/// The same for black pixels.
const BLACK: &str = "\
    0000110111 010 11 10 011 0011 0010 00011 000101 000100 0000100 0000101 0000111 00000100 \
    00000111 000011000 0000010111 0000011000 0000001000 00001100111 00001101000 00001101100 \
    00000110111 00000101000 00000010111 00000011000 000011001010 000011001011 000011001100 \
    000011001101 000001101000 000001101001 000001101010 000001101011 000011010010 000011010011 \
    000011010100 000011010101 000011010110 000011010111 000001101100 000001101101 000011011010 \
    000011011011 000001010100 000001010101 000001010110 000001010111 000001100100 000001100101 \
    000001010010 000001010011 000000100100 000000110111 000000111000 000000100111 000000101000 \
    000001011000 000001011001 000000101011 000000101100 000001011010 000001100110 000001100111 \
    0000001111 000011001000 000011001001 000001011011 000000110011 000000110100 000000110101 \
    0000001101100 0000001101101 0000001001010 0000001001011 0000001001100 0000001001101 \
    0000001110010 0000001110011 0000001110100 0000001110101 0000001110110 0000001110111 \
    0000001010010 0000001010011 0000001010100 0000001010101 0000001011010 0000001011011 \
    0000001100100 0000001100101";

/// The codes for 1792, 1856 and so on, for both colors.
const LONG: &str = "\
    00000001000 00000001100 00000001101 000000010010 000000010011 000000010100 000000010101 \
    000000010110 000000010111 000000011100 000000011101 000000011110 000000011111";

/// The longest code, in bits.
const MAX_BITS: u32 = 13;

/// For the next 13 bits, the length of the run times 16 plus that of the code, or 0.
type Table = Vec<u16>;

static TABLES: LazyLock<[Table; 2]> = LazyLock::new(|| {
    [WHITE, BLACK].map(|codes| {
        let mut table = vec![0; 1 << MAX_BITS];
        for (i, code) in codes.split(' ').chain(LONG.split(' ')).enumerate() {
            let run = if i < 64 { i } else { (i - 63) * 64 };
            let bits = code.bytes().fold(0, |bits, digit| bits << 1 | usize::from(digit - b'0'));
            let free = MAX_BITS as usize - code.len();
            table[bits << free..(bits + 1) << free].fill((run << 4 | code.len()) as u16);
        }
        table
    })
});

/// What the parameters of the filter say.
#[derive(Clone, Debug)]
pub struct Params {
    /// Negative if all rows refer to the one before, positive if some do.
    pub k: i64,
    pub columns: usize,
    /// Zero if it is not known.
    pub rows: usize,
    /// Whether each row starts at a whole byte.
    pub is_aligned: bool,
    pub black_is_one: bool,
}

struct Bits<'a> {
    data: &'a [u8],
    /// In bits.
    at: usize,
}

impl Bits<'_> {
    /// Returns the next bits. There are zeros after the end.
    fn peek(&self, count: u32) -> u32 {
        let start = self.at / 8;
        let bytes = (0..4).map(|i| self.data.get(start + i).copied().unwrap_or(0));
        let word = bytes.fold(0, |word, byte| word << 8 | u32::from(byte));
        word << (self.at % 8) >> (32 - count)
    }

    fn is_at_end(&self) -> bool {
        self.at >= self.data.len() * 8
    }

    /// Reads how many pixels of a color follow, or `None` if there is no such code.
    fn run(&mut self, is_black: bool) -> Option<usize> {
        let table = &TABLES[usize::from(is_black)];
        let mut total = 0usize;
        loop {
            let entry = usize::from(table[self.peek(MAX_BITS) as usize]);
            if entry == 0 || self.is_at_end() {
                return None;
            }
            self.at += entry & 15;
            let run = entry >> 4;
            total = total.saturating_add(run);
            if run < 64 {
                return Some(total);
            }
        }
    }

    /// Goes past the mark for the end of a line, if it comes next: at least 11 zeros and a one.
    fn end_of_line(&mut self) -> bool {
        if self.peek(11) != 0 {
            return false;
        }
        let before = self.at;
        while !self.is_at_end() {
            self.at += 1;
            if self.peek(1) == 1 {
                self.at += 1;
                return true;
            }
        }
        self.at = before;
        false
    }
}

/// How a row in two dimensions goes on.
enum Mode {
    Pass,
    Horizontal,
    /// The color changes this far from where it does in the row before.
    Vertical(isize),
}

fn mode(bits: &mut Bits) -> Option<Mode> {
    let next = bits.peek(7);
    let (length, mode) = match next {
        0b100_0000.. => (1, Mode::Vertical(0)),
        0b011_0000.. => (3, Mode::Vertical(1)),
        0b010_0000.. => (3, Mode::Vertical(-1)),
        0b001_0000.. => (3, Mode::Horizontal),
        0b000_1000.. => (4, Mode::Pass),
        0b000_0110.. => (6, Mode::Vertical(2)),
        0b000_0100.. => (6, Mode::Vertical(-2)),
        0b000_0011 => (7, Mode::Vertical(3)),
        0b000_0010 => (7, Mode::Vertical(-3)),
        _ => return None,
    };
    bits.at += length;
    Some(mode)
}

/// Reads a row on its own into the places where the color changes. Rows start with white. Returns
/// whether it is whole.
fn row_1d(bits: &mut Bits, columns: usize, row: &mut Vec<usize>) -> bool {
    let mut at = 0;
    let mut is_black = false;
    while at < columns {
        let Some(run) = bits.run(is_black) else { return false };
        at = at.saturating_add(run).min(columns);
        row.push(at);
        is_black = !is_black;
    }
    true
}

/// Reads a row that refers to the one before.
fn row_2d(bits: &mut Bits, columns: usize, before: &[usize], row: &mut Vec<usize>) -> bool {
    let change = |i: usize| before.get(i).copied().unwrap_or(columns);
    let mut at = 0;
    let mut is_black = false;
    // The next change in the row before.
    let mut i = 0;
    while at < columns {
        // A change at the start of the row counts too.
        let is_past = |place: usize| place > at || row.is_empty() && at == 0;
        while i > 0 && is_past(change(i - 1)) {
            i -= 1;
        }
        while i < before.len() && !is_past(change(i)) {
            i += 1;
        }
        // Changes to black are at even places.
        i += usize::from((i % 2 == 1) != is_black);
        if bits.is_at_end() {
            return false;
        }
        match mode(bits) {
            Some(Mode::Pass) => at = change(i + 1),
            Some(Mode::Horizontal) => {
                for is_black in [is_black, !is_black] {
                    let Some(run) = bits.run(is_black) else { return false };
                    at = at.saturating_add(run).min(columns);
                    row.push(at);
                }
            }
            Some(Mode::Vertical(offset)) => {
                let place = change(i).saturating_add_signed(offset).min(columns);
                if place < at {
                    return false;
                }
                at = place;
                row.push(at);
                is_black = !is_black;
            }
            None => return false,
        }
    }
    true
}

pub fn decode(data: &[u8], params: &Params, limit: usize) -> Result<Output> {
    let &Params { k, columns, rows, .. } = params;
    let stride = columns.div_ceil(8);
    check_size(stride.saturating_mul(rows), limit)?;
    let mut bits = Bits { data, at: 0 };
    let mut out = Vec::new();
    let mut before = Vec::new();
    let mut row = Vec::new();
    let mut is_damaged = false;
    let mut count = 0;
    while (rows == 0 || count < rows) && columns > 0 {
        if params.is_aligned {
            // There can be zeros before the mark for the end of a line, so that it ends at a byte.
            let start = bits.at;
            if !bits.end_of_line() {
                bits.at = start.next_multiple_of(8);
            } else {
                bits.at -= 12;
            }
        }
        // Several of these marks are the end of the image.
        let mut marks = 0;
        let mut is_1d = k == 0;
        loop {
            let has_mark = bits.end_of_line();
            marks += usize::from(has_mark);
            if k > 0 && (has_mark || marks == 0) {
                is_1d = bits.peek(1) == 1;
                bits.at += 1;
            }
            if !has_mark {
                break;
            }
        }
        if marks >= 2 || bits.is_at_end() {
            break;
        }
        row.clear();
        let is_whole = if is_1d {
            row_1d(&mut bits, columns, &mut row)
        } else {
            row_2d(&mut bits, columns, &before, &mut row)
        };
        if !is_whole && rows == 0 && row.is_empty() && bits.at + 8 > data.len() * 8 {
            // Only the padding of the last byte is left.
            break;
        }
        if !is_whole {
            is_damaged = true;
            if k < 0 || !skip_to_mark(&mut bits) {
                break;
            }
        }
        check_size(out.len() + stride, limit)?;
        draw(&row, columns, &mut out);
        std::mem::swap(&mut before, &mut row);
        count += 1;
    }
    if count < rows {
        is_damaged = true;
        out.resize(rows * stride, 0);
    }
    if !params.black_is_one {
        out.iter_mut().for_each(|byte| *byte = !*byte);
    }
    Ok(Output { data: out, is_damaged })
}

/// Goes to the next mark for the end of a line.
fn skip_to_mark(bits: &mut Bits) -> bool {
    while !bits.is_at_end() {
        if bits.peek(12) == 1 {
            return true;
        }
        bits.at += 1;
    }
    false
}

/// Adds a row to the image. Black is one.
fn draw(changes: &[usize], columns: usize, out: &mut Vec<u8>) {
    let start = out.len();
    out.resize(start + columns.div_ceil(8), 0);
    let row = &mut out[start..];
    for run in changes.chunks(2) {
        let (from, to) = (run[0], run.get(1).copied().unwrap_or(columns));
        if from >= to {
            continue;
        }
        let (first, last) = (from / 8, (to - 1) / 8);
        let from_mask = 0xff >> (from % 8);
        let to_mask = 0xff << (7 - (to - 1) % 8);
        if first == last {
            row[first] |= from_mask & to_mask;
        } else {
            row[first] |= from_mask;
            row[first + 1..last].fill(0xff);
            row[last] |= to_mask;
        }
    }
}
