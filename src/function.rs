//! Functions, which turn numbers into other numbers. Some color spaces need them.

use crate::document::Pdf;
use crate::object::{Dict, Object};
use crate::parser::{Parser, Token};

/// How deep functions, or blocks of scripts, can be inside each other.
const MAX_DEPTH: usize = 16;

#[derive(Clone, Debug)]
pub struct Function {
    /// Pairs of the lowest and highest number for each input.
    domain: Vec<f64>,
    /// The same for each result, or empty.
    range: Vec<f64>,
    kind: Kind,
}

#[derive(Clone, Debug)]
enum Kind {
    Sampled(Samples),
    /// The numbers for zero and one, and the exponent in between.
    Power {
        zero: Vec<f64>,
        one: Vec<f64>,
        exponent: f64,
    },
    /// Different functions for parts of the domain.
    Stitched {
        functions: Vec<Function>,
        bounds: Vec<f64>,
        encode: Vec<f64>,
    },
    Script(Vec<Op>),
}

#[derive(Clone, Debug)]
struct Samples {
    data: Vec<u8>,
    bits: usize,
    /// The number of samples in each dimension.
    sizes: Vec<usize>,
    encode: Vec<f64>,
    decode: Vec<f64>,
}

#[derive(Clone, Debug)]
enum Op {
    Push(f64),
    Call(String),
    Block(Vec<Op>),
}

impl Function {
    pub fn read(pdf: &Pdf, object: &Object) -> Option<Function> {
        Function::read_at_depth(pdf, object, 0)
    }

    fn read_at_depth(pdf: &Pdf, object: &Object, depth: usize) -> Option<Function> {
        if depth > MAX_DEPTH {
            return None;
        }
        let object = pdf.resolve(object);
        let dict = object.as_dict()?;
        let numbers = |key| pdf.get_numbers(dict, key);
        let domain = numbers("Domain").filter(|domain| domain.len() >= 2)?;
        let range = numbers("Range").unwrap_or_default();
        let kind = match pdf.get(dict, "FunctionType").as_integer()? {
            0 => {
                let data = pdf.stream_data(object.as_stream()?).ok()?.data;
                Kind::Sampled(Samples::read(pdf, dict, data, &domain, &range)?)
            }
            2 => Kind::Power {
                zero: numbers("C0").unwrap_or(vec![0.0]),
                one: numbers("C1").unwrap_or(vec![1.0]),
                exponent: pdf.get(dict, "N").as_number()?,
            },
            3 => {
                let functions = pdf.get(dict, "Functions");
                let functions = functions.as_array()?.iter();
                let functions = functions.map(|f| Function::read_at_depth(pdf, f, depth + 1));
                let functions = functions.collect::<Option<Vec<_>>>()?;
                let (bounds, encode) = (numbers("Bounds")?, numbers("Encode")?);
                let count = functions.len();
                if count == 0 || bounds.len() + 1 < count || encode.len() < 2 * count {
                    return None;
                }
                Kind::Stitched { functions, bounds, encode }
            }
            4 => {
                let data = pdf.stream_data(object.as_stream()?).ok()?.data;
                let mut parser = Parser::for_contents(&data);
                let is_script = parser.token() == Some(Token::Keyword(b"{"));
                Kind::Script(is_script.then(|| block(&mut parser, 0))?)
            }
            _ => return None,
        };
        Some(Function { domain, range, kind })
    }

    /// Returns no numbers if the function is damaged.
    pub fn call(&self, input: &[f64]) -> Vec<f64> {
        let domain = self.domain.as_chunks::<2>().0;
        let input: Vec<f64> =
            input.iter().zip(domain).map(|(&x, d)| clamp(x, d[0], d[1])).collect();
        let Some(&x) = input.first() else { return Vec::new() };
        let mut out = match &self.kind {
            Kind::Sampled(samples) => samples.interpolate(&input, domain),
            Kind::Power { zero, one, exponent } => {
                let part = x.powf(*exponent);
                zero.iter().zip(one).map(|(zero, one)| zero + part * (one - zero)).collect()
            }
            Kind::Stitched { functions, bounds, encode } => {
                let bounds = &bounds[..functions.len() - 1];
                let i = bounds.iter().take_while(|&&bound| x >= bound).count();
                let from = if i == 0 { domain[0][0] } else { bounds[i - 1] };
                let to = bounds.get(i).copied().unwrap_or(domain[0][1]);
                functions[i].call(&[scale(x, from, to, encode[2 * i], encode[2 * i + 1])])
            }
            Kind::Script(ops) => {
                let mut stack = input;
                match run(ops, &mut stack) {
                    // Only the last ones count.
                    Some(()) => stack.split_off(stack.len().saturating_sub(self.range.len() / 2)),
                    None => Vec::new(),
                }
            }
        };
        for (value, range) in out.iter_mut().zip(self.range.as_chunks::<2>().0) {
            *value = clamp(*value, range[0], range[1]);
        }
        out
    }
}

/// Like `f64::clamp`, but without a panic for damaged ranges.
fn clamp(value: f64, low: f64, high: f64) -> f64 {
    value.min(high).max(low)
}

fn scale(x: f64, from: f64, to: f64, new_from: f64, new_to: f64) -> f64 {
    if from == to {
        new_from
    } else {
        new_from + (x - from) * (new_to - new_from) / (to - from)
    }
}

impl Samples {
    fn read(pdf: &Pdf, dict: &Dict, data: Vec<u8>, domain: &[f64], range: &[f64]) -> Option<Self> {
        // Each dimension doubles the work.
        const MAX_DIMENSIONS: usize = 8;
        let sizes = pdf.get_numbers(dict, "Size")?.iter().map(|&n| n as usize).collect::<Vec<_>>();
        let bits = pdf.get(dict, "BitsPerSample").as_integer()? as usize;
        let count = domain.len() / 2;
        let is_valid = matches!(bits, 1 | 2 | 4 | 8 | 12 | 16 | 24 | 32)
            && sizes.len() == count
            && count <= MAX_DIMENSIONS
            && !sizes.contains(&0)
            && range.len() >= 2;
        let default = || sizes.iter().flat_map(|&size| [0.0, size as f64 - 1.0]).collect();
        let encode = pdf.get_numbers(dict, "Encode").filter(|e| e.len() >= 2 * count);
        let decode = pdf.get_numbers(dict, "Decode").filter(|d| d.len() >= range.len());
        let encode = encode.unwrap_or_else(default);
        let decode = decode.unwrap_or_else(|| range.to_vec());
        is_valid.then_some(Samples { data, bits, sizes, encode, decode })
    }

    /// Reads a sample as a number from 0 to 1.
    fn get(&self, index: usize) -> f64 {
        let mut value = 0u64;
        let Some(start) = index.checked_mul(self.bits) else { return 0.0 };
        for bit in start..start.saturating_add(self.bits) {
            let byte = self.data.get(bit / 8).copied().unwrap_or(0);
            value = value << 1 | u64::from(byte >> (7 - bit % 8) & 1);
        }
        value as f64 / ((1u64 << self.bits) - 1) as f64
    }

    fn interpolate(&self, input: &[f64], domain: &[[f64; 2]]) -> Vec<f64> {
        if input.len() < self.sizes.len() {
            return Vec::new();
        }
        let position = |i: usize| {
            let (from, to) = (self.encode[2 * i], self.encode[2 * i + 1]);
            let x = scale(input[i], domain[i][0], domain[i][1], from, to);
            clamp(x, 0.0, self.sizes[i] as f64 - 1.0)
        };
        let positions: Vec<f64> = (0..self.sizes.len()).map(position).collect();
        let decode = self.decode.as_chunks::<2>().0;
        let count = decode.len();
        let mut out = vec![0.0; count];
        // Mix the samples at all corners around the position.
        for corner in 0..1usize << positions.len() {
            let mut weight = 1.0;
            let mut index = 0usize;
            let mut step = 1usize;
            for (i, (&position, &size)) in positions.iter().zip(&self.sizes).enumerate() {
                let is_upper = corner >> i & 1 == 1;
                let part = position.fract();
                weight *= if is_upper { part } else { 1.0 - part };
                let place = position as usize + usize::from(is_upper);
                index = index.saturating_add(place.saturating_mul(step));
                step = step.saturating_mul(size);
            }
            if weight > 0.0 {
                for (i, (out, decode)) in out.iter_mut().zip(decode).enumerate() {
                    let index = index.saturating_mul(count).saturating_add(i);
                    *out += weight * (decode[0] + self.get(index) * (decode[1] - decode[0]));
                }
            }
        }
        out
    }
}

/// Reads a script after its opening bracket.
fn block(parser: &mut Parser, depth: usize) -> Vec<Op> {
    let mut ops = Vec::new();
    while let Some(token) = parser.token() {
        ops.push(match token {
            Token::Keyword(b"}") => break,
            Token::Keyword(b"{") if depth < MAX_DEPTH => Op::Block(block(parser, depth + 1)),
            Token::Keyword(word) => Op::Call(String::from_utf8_lossy(word).into_owned()),
            Token::Object(Object::Bool(value)) => Op::Push(f64::from(value)),
            Token::Object(object) => Op::Push(object.as_number().unwrap_or(0.0)),
        });
    }
    ops
}

/// Runs a script. Truth is 1, and falsehood 0. Returns `None` if something is wrong.
fn run(ops: &[Op], stack: &mut Vec<f64>) -> Option<()> {
    const MAX_STACK: usize = 100;
    for (i, op) in ops.iter().enumerate() {
        let name = match op {
            Op::Push(value) => {
                stack.push(*value);
                continue;
            }
            // Blocks come before the operator that uses them.
            Op::Block(_) => continue,
            Op::Call(name) => &name[..],
        };
        let block = |back: usize| match i.checked_sub(back).map(|i| &ops[i]) {
            Some(Op::Block(ops)) => Some(ops),
            _ => None,
        };
        let is_unary = matches!(
            name,
            "abs"
                | "neg"
                | "ceiling"
                | "floor"
                | "round"
                | "truncate"
                | "cvi"
                | "cvr"
                | "sqrt"
                | "sin"
                | "cos"
                | "ln"
                | "log"
                | "not"
        );
        match name {
            "if" => {
                if stack.pop()? != 0.0 {
                    run(block(1)?, stack)?;
                }
            }
            "ifelse" => {
                let back = if stack.pop()? != 0.0 { 2 } else { 1 };
                run(block(back)?, stack)?;
            }
            "pop" => drop(stack.pop()?),
            "dup" => stack.push(*stack.last()?),
            "exch" => {
                let last = stack.len().checked_sub(2)?;
                stack.swap(last, last + 1);
            }
            "copy" => {
                let count = stack.pop()? as usize;
                let start = stack.len().checked_sub(count)?;
                stack.extend_from_within(start..);
            }
            "index" => {
                let back = stack.pop()? as usize;
                stack.push(*stack.get(stack.len().checked_sub(back.checked_add(1)?)?)?);
            }
            "roll" => {
                let by = stack.pop()? as i64;
                let count = stack.pop()? as usize;
                let start = stack.len().checked_sub(count)?;
                if count > 0 {
                    stack[start..].rotate_right(by.rem_euclid(count as i64) as usize);
                }
            }
            _ if is_unary => {
                let x = stack.pop()?;
                stack.push(unary(name, x));
            }
            _ => {
                let y = stack.pop()?;
                let x = stack.pop()?;
                stack.push(binary(name, x, y)?);
            }
        }
        if stack.len() > MAX_STACK {
            return None;
        }
    }
    Some(())
}

fn unary(name: &str, x: f64) -> f64 {
    match name {
        "abs" => x.abs(),
        "neg" => -x,
        "ceiling" => x.ceil(),
        "floor" => x.floor(),
        "round" => (x + 0.5).floor(),
        "truncate" | "cvi" => x.trunc(),
        "sqrt" => x.max(0.0).sqrt(),
        "sin" => x.to_radians().sin(),
        "cos" => x.to_radians().cos(),
        "ln" => x.ln(),
        "log" => x.log10(),
        "not" => f64::from(x == 0.0),
        _ => x,
    }
}

fn binary(name: &str, x: f64, y: f64) -> Option<f64> {
    let (whole_x, whole_y) = (x as i64, y as i64);
    Some(match name {
        "add" => x + y,
        "sub" => x - y,
        "mul" => x * y,
        "div" => x / y,
        "idiv" => whole_x.checked_div(whole_y)? as f64,
        "mod" => whole_x.checked_rem(whole_y)? as f64,
        "exp" => x.powf(y),
        "atan" => x.atan2(y).to_degrees().rem_euclid(360.0),
        "eq" => f64::from(x == y),
        "ne" => f64::from(x != y),
        "gt" => f64::from(x > y),
        "ge" => f64::from(x >= y),
        "lt" => f64::from(x < y),
        "le" => f64::from(x <= y),
        "and" => (whole_x & whole_y) as f64,
        "or" => (whole_x | whole_y) as f64,
        "xor" => (whole_x ^ whole_y) as f64,
        "bitshift" if y >= 0.0 => whole_x.checked_shl(whole_y as u32)? as f64,
        "bitshift" => whole_x.checked_shr(whole_y.unsigned_abs() as u32)? as f64,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn check(script: &str, input: &[f64], expected: &[f64]) {
        let mut parser = Parser::for_contents(script.as_bytes());
        let mut stack = input.to_vec();
        assert_eq!(run(&block(&mut parser, 0), &mut stack), Some(()));
        assert_eq!(stack, expected);
    }

    #[test]
    fn scripts() {
        check("dup mul exch 2 div", &[4.0, 3.0], &[9.0, 2.0]);
        check("0.5 gt { 1 } { 2 3 } ifelse", &[0.4], &[2.0, 3.0]);
        check("0.5 gt { 1 } if", &[0.4], &[]);
        check("3 1 roll", &[1.0, 2.0, 3.0], &[3.0, 1.0, 2.0]);
        check("3 -1 roll 1 index", &[1.0, 2.0, 3.0], &[2.0, 3.0, 1.0, 3.0]);
        check("2 copy add", &[1.0, 2.0], &[1.0, 2.0, 3.0]);
        check("7 2 idiv 1 0 atan true not", &[], &[3.0, 90.0, 0.0]);
    }

    #[test]
    fn wrong_scripts() {
        for script in ["add", "1 roll", "5 copy", "1 0 idiv", "1 if", "1 2 what", "-1 index"] {
            let mut parser = Parser::for_contents(script.as_bytes());
            assert_eq!(run(&block(&mut parser, 0), &mut Vec::new()), None, "{script}");
        }
    }
}
