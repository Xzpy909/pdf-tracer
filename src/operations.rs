//! Takes the contents of pages apart into operators and what they apply to.

use std::sync::Arc;

use crate::object::{Dict, Object, Source, Stream};
use crate::parser::{find, is_space, Parser, Token};

/// An operator in the contents of a page, such as `Tj`, which shows text.
#[derive(Clone, Debug, PartialEq)]
pub struct Operation<'a> {
    /// The operator. Images inside of the contents have the operator `BI`, and a stream as operand.
    pub operator: &'a str,
    /// What comes before the operator.
    pub operands: Vec<Object>,
}

/// Takes the contents of a page apart, see [`Page::content_data`](crate::Page::content_data).
#[derive(Clone)]
pub struct Operations<'a> {
    parser: Parser<'a>,
}

impl<'a> Operations<'a> {
    /// Starts with the first operator.
    pub fn new(data: &'a [u8]) -> Self {
        Operations { parser: Parser::for_contents(data) }
    }

    /// Reads an image after `BI`.
    fn image(&mut self) -> Object {
        let dict = self.parser.inline_dict();
        // One space comes before the data.
        if self.parser.rest().first().is_some_and(|&byte| is_space(byte)) {
            self.parser.at += 1;
        }
        let data = self.parser.rest();
        let start = size_without_filter(&dict).unwrap_or(0).min(data.len());
        let length = end_of_image(data, start).or_else(|| end_of_image(data, 0));
        let data = &data[..length.unwrap_or(data.len())];
        self.parser.at += data.len();
        self.parser.eat(b"EI");
        Object::Stream(Stream { dict, source: Source::Inline(Arc::from(data)) })
    }
}

impl<'a> Iterator for Operations<'a> {
    type Item = Operation<'a>;

    fn next(&mut self) -> Option<Operation<'a>> {
        /// No operator needs more. Colors have the most.
        const MAX_OPERANDS: usize = 64;
        let mut operands = Vec::new();
        loop {
            match self.parser.token()? {
                Token::Object(object) => {
                    if operands.len() == MAX_OPERANDS {
                        operands.clear();
                    }
                    operands.push(object);
                }
                Token::Keyword(b"BI") => {
                    return Some(Operation { operator: "BI", operands: vec![self.image()] });
                }
                Token::Keyword(word) => {
                    let operator = std::str::from_utf8(word).unwrap_or("");
                    return Some(Operation { operator, operands });
                }
            }
        }
    }
}

/// Calculates the size of an image that is not compressed, so that its data is not taken for its
/// end.
fn size_without_filter(dict: &Dict) -> Option<usize> {
    let either = |long, short| if dict.contains(long) { dict.get(long) } else { dict.get(short) };
    if *either("Filter", "F") != Object::Null {
        return None;
    }
    let number = |long, short| usize::try_from(either(long, short).as_integer()?).ok();
    let is_stencil = either("ImageMask", "IM").as_bool() == Some(true);
    let components = match either("ColorSpace", "CS").as_name() {
        Some("RGB" | "DeviceRGB") => 3,
        Some("CMYK" | "DeviceCMYK") => 4,
        _ => 1,
    };
    let bits = if is_stencil { 1 } else { number("BitsPerComponent", "BPC")? };
    let row = number("Width", "W")?.checked_mul(components)?.checked_mul(bits)?;
    row.div_ceil(8).checked_mul(number("Height", "H")?)
}

/// Finds the operator `EI`. The data can contain the same letters, so what follows must look like
/// text.
fn end_of_image(data: &[u8], start: usize) -> Option<usize> {
    let mut at = start;
    loop {
        at += find(&data[at..], b"EI")?;
        let is_word = (at == start || is_space(data[at - 1]))
            && data.get(at + 2).is_none_or(|&byte| is_space(byte));
        let after = data[at + 2..].iter().take(12);
        if is_word && after.clone().all(|&byte| is_space(byte) || (32..127).contains(&byte)) {
            return Some(at);
        }
        at += 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operators_and_operands() {
        let operations: Vec<_> =
            Operations::new(b"q 1 0 0 1 5 -.5 cm/F1 12 Tf[(a)-20(b)]TJ T*").collect();
        let operators: Vec<_> = operations.iter().map(|o| (o.operator, o.operands.len())).collect();
        assert_eq!(operators, [("q", 0), ("cm", 6), ("Tf", 2), ("TJ", 1), ("T*", 0)]);
    }

    #[test]
    fn images() {
        let data = b"BI /W 4 /H 2 /BPC 8 /CS /G ID \nEI EI \xff EI Q BI /W 1 /F /AHx ID 00> EI Q";
        let operations: Vec<_> = Operations::new(data).collect();
        let operators: Vec<_> = operations.iter().map(|o| o.operator).collect();
        assert_eq!(operators, ["BI", "Q", "BI", "Q"]);
        let data = |i: usize| match &operations[i].operands[0].as_stream().unwrap().source {
            Source::Inline(data) => data.to_vec(),
            _ => Vec::new(),
        };
        assert_eq!(data(0), b"\nEI EI \xff ");
        assert_eq!(data(2), b"00> ");
    }
}
