//! Filters, which compress the data of streams or turn it into text.

mod ccitt;
mod flate;
mod predictor;
mod simple;

pub use ccitt::Params as CcittParams;

use crate::error::{Error, Result};
use crate::object::Dict;

/// What a filter returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub data: Vec<u8>,
    /// Whether something is missing or wrong.
    pub is_damaged: bool,
}

fn check_size(size: usize, limit: usize) -> Result<()> {
    if size <= limit {
        Ok(())
    } else {
        Err(Error::TooLarge)
    }
}

/// Undoes a filter. The parameters must not have references.
pub fn decode(name: &str, params: &Dict, data: &[u8], limit: usize) -> Result<Output> {
    let number = |key: &str, default: i64| params.get(key).as_integer().unwrap_or(default);
    let size = |key: &str, default: i64| usize::try_from(number(key, default)).unwrap_or(0);
    let flag = |key: &str| params.get(key).as_bool().unwrap_or(false);
    let predictor = predictor::Params {
        predictor: number("Predictor", 1),
        colors: size("Colors", 1),
        bits: size("BitsPerComponent", 8),
        columns: size("Columns", 1),
    };
    match name {
        "FlateDecode" | "Fl" => predictor::undo(flate::decode(data, limit)?, &predictor),
        "LZWDecode" | "LZW" => {
            predictor::undo(simple::lzw(data, number("EarlyChange", 1) != 0, limit)?, &predictor)
        }
        "ASCIIHexDecode" | "AHx" => Ok(simple::hex(data)),
        "ASCII85Decode" | "A85" => Ok(simple::ascii85(data)),
        "RunLengthDecode" | "RL" => simple::run_length(data, limit),
        "CCITTFaxDecode" | "CCF" => {
            let params = CcittParams {
                k: number("K", 0),
                columns: size("Columns", 1728),
                rows: size("Rows", 0),
                is_aligned: flag("EncodedByteAlign"),
                black_is_one: flag("BlackIs1"),
            };
            ccitt::decode(data, &params, limit)
        }
        // The data is as it was. Decryptors know what this means.
        "Crypt" => Ok(Output { data: data.to_vec(), is_damaged: false }),
        _ => Err(Error::Unsupported("filter")),
    }
}
