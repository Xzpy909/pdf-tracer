//! Reads objects from bytes.

use crate::object::{Dict, Object, Ref};

/// How deep arrays and dictionaries can be inside each other.
const MAX_DEPTH: usize = 100;

pub fn is_space(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

pub fn is_delimiter(byte: u8) -> bool {
    matches!(byte, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn is_regular(byte: u8) -> bool {
    !is_space(byte) && !is_delimiter(byte)
}

/// What a file is made of.
#[derive(Debug, PartialEq)]
pub enum Token<'a> {
    Object(Object),
    /// A word that is not an object, such as an operator.
    Keyword(&'a [u8]),
}

/// Reads one object after the other.
#[derive(Clone)]
pub struct Parser<'a> {
    pub data: &'a [u8],
    pub at: usize,
    /// Whether to look for references. There are none in the contents of pages.
    has_refs: bool,
}

impl<'a> Parser<'a> {
    pub fn new(data: &'a [u8], at: usize) -> Self {
        Parser { data, at, has_refs: true }
    }

    pub fn for_contents(data: &'a [u8]) -> Self {
        Parser { data, at: 0, has_refs: false }
    }

    pub fn rest(&self) -> &'a [u8] {
        self.data.get(self.at..).unwrap_or(&[])
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.at).copied()
    }

    /// Goes past spaces and comments.
    pub fn skip_space(&mut self) {
        while let Some(byte) = self.peek() {
            if byte == b'%' {
                let is_end = |&b: &u8| b == b'\n' || b == b'\r';
                self.at += self.rest().iter().position(is_end).unwrap_or(self.rest().len());
            } else if is_space(byte) {
                self.at += 1;
            } else {
                return;
            }
        }
    }

    /// Goes past a word, if it comes next.
    pub fn eat(&mut self, word: &[u8]) -> bool {
        self.skip_space();
        let is_next = self.rest().starts_with(word);
        if is_next {
            self.at += word.len();
        }
        is_next
    }

    /// Reads a number without sign or point, as in a reference.
    pub fn unsigned(&mut self) -> Option<u64> {
        self.skip_space();
        let count = self.rest().iter().take_while(|b| b.is_ascii_digit()).count();
        let digits = std::str::from_utf8(&self.rest()[..count]).ok()?;
        let value = digits.parse().ok()?;
        self.at += count;
        Some(value)
    }

    /// Reads the start of an indirect object, such as `12 0 obj`.
    pub fn object_start(&mut self) -> Option<Ref> {
        let number = u32::try_from(self.unsigned()?).ok()?;
        let generation = u16::try_from(self.unsigned()?).ok()?;
        self.eat(b"obj").then_some(Ref { number, generation })
    }

    /// Reads an object. Keywords count as null.
    pub fn object(&mut self) -> Object {
        let start = self.at;
        match self.token() {
            Some(Token::Object(object)) => object,
            Some(Token::Keyword(word)) => {
                // Such as `endobj` after an object that is missing.
                if word.starts_with(b"end") {
                    self.at = start;
                }
                Object::Null
            }
            None => Object::Null,
        }
    }

    /// Reads the next object or keyword, or `None` at the end.
    pub fn token(&mut self) -> Option<Token<'a>> {
        self.token_at_depth(0)
    }

    fn token_at_depth(&mut self, depth: usize) -> Option<Token<'a>> {
        self.skip_space();
        let start = self.at;
        let byte = self.peek()?;
        self.at += 1;
        let object = match byte {
            b'/' => Object::Name(self.name()),
            b'(' => Object::String(self.literal_string()),
            b'<' if self.peek() == Some(b'<') => {
                self.at += 1;
                Object::Dict(self.dict(depth))
            }
            b'<' => Object::String(self.hex_string()),
            b'[' => Object::Array(self.array(depth)),
            b'>' if self.peek() == Some(b'>') => {
                self.at += 1;
                return Some(Token::Keyword(b">>"));
            }
            b'>' | b']' | b'{' | b'}' | b')' => {
                return Some(Token::Keyword(&self.data[start..self.at]))
            }
            b'+' | b'-' | b'.' | b'0'..=b'9' => self.number(start),
            _ => {
                let count = self.rest().iter().take_while(|&&b| is_regular(b)).count();
                self.at += count;
                match &self.data[start..self.at] {
                    b"true" => Object::Bool(true),
                    b"false" => Object::Bool(false),
                    b"null" => Object::Null,
                    word => return Some(Token::Keyword(word)),
                }
            }
        };
        Some(Token::Object(object))
    }

    /// Reads a number or a reference. Damaged numbers count as far as they make sense, as in other
    /// programs.
    fn number(&mut self, start: usize) -> Object {
        self.at = start;
        let mut is_negative = false;
        while let Some(sign @ (b'+' | b'-')) = self.peek() {
            is_negative |= sign == b'-';
            self.at += 1;
        }
        let mut whole = 0i64;
        let mut value = 0.0f64;
        let mut divisor = 1.0;
        let mut has_point = false;
        let mut digits = 0;
        while let Some(byte) = self.peek() {
            match byte {
                b'0'..=b'9' => {
                    let digit = byte - b'0';
                    digits += 1;
                    if !has_point {
                        whole = whole.saturating_mul(10).saturating_add(digit.into());
                        // Larger ones make no sense, and would become infinite at some point.
                        value = (value * 10.0 + f64::from(digit)).min(1e30);
                    } else if divisor < 1e15 {
                        divisor *= 10.0;
                        value = value * 10.0 + f64::from(digit);
                    }
                }
                b'.' if !has_point => has_point = true,
                // Such as "12-34", which others read as 12.
                b'-' | b'.' => {}
                _ => break,
            }
            self.at += 1;
            if matches!(byte, b'-') {
                let is_rest = |b: &&u8| matches!(b, b'0'..=b'9' | b'.' | b'-');
                self.at += self.rest().iter().take_while(is_rest).count();
                break;
            }
        }
        if has_point || whole == i64::MAX {
            value /= divisor;
            return Object::Real(if is_negative { -value } else { value });
        }
        if self.has_refs && !is_negative && digits > 0 && self.peek().is_some_and(is_space) {
            if let Some(reference) = self.end_of_ref(whole) {
                return Object::Ref(reference);
            }
        }
        Object::Integer(if is_negative { -whole } else { whole })
    }

    /// Looks for the rest of a reference such as `12 0 R`, after the first number.
    fn end_of_ref(&mut self, number: i64) -> Option<Ref> {
        let mut ahead = self.clone();
        let number = u32::try_from(number).ok()?;
        let generation = u16::try_from(ahead.unsigned()?).ok()?;
        ahead.skip_space();
        let is_ref = ahead.peek() == Some(b'R')
            && !ahead.data.get(ahead.at + 1).copied().is_some_and(is_regular);
        if !is_ref {
            return None;
        }
        self.at = ahead.at + 1;
        Some(Ref { number, generation })
    }

    fn name(&mut self) -> String {
        let count = self.rest().iter().take_while(|&&b| is_regular(b)).count();
        let raw = &self.rest()[..count];
        self.at += count;
        let mut name = Vec::with_capacity(count);
        let mut at = 0;
        while let Some(&byte) = raw.get(at) {
            let code = raw
                .get(at + 1..at + 3)
                .and_then(|digits| Some(hex_digit(digits[0])? << 4 | hex_digit(digits[1])?));
            match code {
                Some(code) if byte == b'#' => {
                    name.push(code);
                    at += 3;
                }
                _ => {
                    name.push(byte);
                    at += 1;
                }
            }
        }
        String::from_utf8(name)
            .unwrap_or_else(|error| error.as_bytes().iter().map(|&b| char::from(b)).collect())
    }

    fn literal_string(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut depth = 0;
        while let Some(byte) = self.peek() {
            self.at += 1;
            match byte {
                b'(' => depth += 1,
                b')' if depth == 0 => break,
                b')' => depth -= 1,
                b'\\' => {
                    self.escape(&mut out);
                    continue;
                }
                // All ends of lines count as the same.
                b'\r' => {
                    if self.peek() == Some(b'\n') {
                        self.at += 1;
                    }
                    out.push(b'\n');
                    continue;
                }
                _ => {}
            }
            out.push(byte);
        }
        out
    }

    /// Reads what comes after a backslash in a string.
    fn escape(&mut self, out: &mut Vec<u8>) {
        let Some(byte) = self.peek() else { return };
        self.at += 1;
        match byte {
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'0'..=b'7' => {
                let mut code = u32::from(byte - b'0');
                for _ in 0..2 {
                    let Some(digit @ b'0'..=b'7') = self.peek() else { break };
                    code = code * 8 + u32::from(digit - b'0');
                    self.at += 1;
                }
                out.push(code as u8);
            }
            // The string goes on in the next line.
            b'\r' => {
                if self.peek() == Some(b'\n') {
                    self.at += 1;
                }
            }
            b'\n' => {}
            _ => out.push(byte),
        }
    }

    fn hex_string(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut high = None;
        while let Some(byte) = self.peek() {
            self.at += 1;
            if byte == b'>' {
                break;
            }
            let Some(digit) = hex_digit(byte) else { continue };
            match high.take() {
                Some(high) => out.push(high << 4 | digit),
                None => high = Some(digit),
            }
        }
        out.extend(high.map(|high| high << 4));
        out
    }

    fn array(&mut self, depth: usize) -> Vec<Object> {
        let mut out = Vec::new();
        if depth >= MAX_DEPTH {
            return out;
        }
        loop {
            let start = self.at;
            match self.token_at_depth(depth + 1) {
                Some(Token::Object(object)) => out.push(object),
                Some(Token::Keyword(b"]")) | None => return out,
                Some(Token::Keyword(word)) if is_end(word) => {
                    self.at = start;
                    return out;
                }
                Some(Token::Keyword(_)) => {}
            }
        }
    }

    /// Reads a dictionary after `<<`.
    fn dict(&mut self, depth: usize) -> Dict {
        let mut dict = Dict::default();
        if depth >= MAX_DEPTH {
            return dict;
        }
        loop {
            let start = self.at;
            let key = match self.token_at_depth(depth + 1) {
                Some(Token::Object(Object::Name(key))) => key,
                Some(Token::Keyword(b">>")) | None => return dict,
                Some(Token::Keyword(word)) if is_end(word) => {
                    self.at = start;
                    return dict;
                }
                Some(_) => continue,
            };
            let start = self.at;
            match self.token_at_depth(depth + 1) {
                // The last one counts if a name is there twice, as in most programs.
                Some(Token::Object(value)) => drop(dict.0.insert(key, value)),
                Some(Token::Keyword(b">>")) | None => return dict,
                Some(Token::Keyword(word)) if is_end(word) => {
                    self.at = start;
                    return dict;
                }
                Some(Token::Keyword(_)) => {}
            }
        }
    }

    /// Reads the dictionary of an image in the contents of a page, up to the data.
    pub fn inline_dict(&mut self) -> Dict {
        let mut dict = Dict::default();
        while let Some(token) = self.token() {
            match token {
                Token::Object(Object::Name(key)) => {
                    let value = self.object();
                    dict.0.insert(key, value);
                }
                Token::Keyword(b"ID") => break,
                _ => {}
            }
        }
        dict
    }
}

/// Whether a keyword ends an object, even if brackets are still open.
fn is_end(word: &[u8]) -> bool {
    matches!(word, b"endobj" | b"stream" | b"endstream" | b"xref" | b"trailer")
}

pub fn hex_digit(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).map(|digit| digit as u8)
}

/// Finds the first place of some bytes.
pub fn find(data: &[u8], pattern: &[u8]) -> Option<usize> {
    let (&first, rest) = pattern.split_first()?;
    let mut at = 0;
    loop {
        at += data.get(at..)?.iter().position(|&b| b == first)?;
        if data[at + 1..].starts_with(rest) {
            return Some(at);
        }
        at += 1;
    }
}

/// Finds the last place of some bytes.
pub fn find_last(data: &[u8], pattern: &[u8]) -> Option<usize> {
    data.windows(pattern.len()).rposition(|part| part == pattern)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Object {
        Parser::new(text.as_bytes(), 0).object()
    }

    #[test]
    fn numbers() {
        assert_eq!(read("42"), Object::Integer(42));
        assert_eq!(read("-17 "), Object::Integer(-17));
        assert_eq!(read("--5"), Object::Integer(-5));
        assert_eq!(read("12-34"), Object::Integer(12));
        assert_eq!(read("-.5"), Object::Real(-0.5));
        assert_eq!(read("4."), Object::Real(4.0));
        assert!(matches!(read("99999999999999999999"), Object::Real(_)));
    }

    #[test]
    fn strings_and_names() {
        let string = |text| read(text).as_string().unwrap().to_vec();
        assert_eq!(string(r"(a(b)c\)\n\101\7)"), b"a(b)c)\nA\x07");
        assert_eq!(string("(one\\\r\ntwo\r\nthree)"), b"onetwo\nthree");
        assert_eq!(string("<48 65 6C6c 7>"), b"Hellp");
        assert_eq!(read("/A#20B#zz"), Object::Name("A B#zz".into()));
        assert_eq!(read("/A#e9"), Object::Name("A\u{e9}".into()));
    }

    #[test]
    fn nested() {
        let object = read("<</A[1 0 R 2 0 3]/B<</C true>>/E 5 % note\n/D null>>");
        let dict = object.as_dict().unwrap();
        let reference = Object::Ref(Ref { number: 1, generation: 0 });
        let numbers = [2, 0, 3].map(Object::Integer);
        let expected: Vec<_> = [reference].into_iter().chain(numbers).collect();
        assert_eq!(dict.get("A").as_array().unwrap(), expected);
        assert_eq!(dict.get("B").as_dict().unwrap().get("C"), &Object::Bool(true));
        // Too deep, but it must come to an end.
        read(&"[".repeat(100_000));
        read(&"<</A".repeat(100_000));
    }

    #[test]
    fn open_brackets() {
        let mut parser = Parser::new(b"<</A [1 2 endobj", 0);
        let object = parser.object();
        assert_eq!(object.as_dict().unwrap().get("A").as_array().unwrap().len(), 2);
        assert!(parser.eat(b"endobj"));
    }

    #[test]
    fn searching() {
        assert_eq!(find(b"aababc", b"abc"), Some(3));
        assert_eq!(find(b"aabab", b"abc"), None);
        assert_eq!(find_last(b"abcab", b"ab"), Some(3));
    }
}
