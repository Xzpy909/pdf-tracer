use std::fmt;

/// Result alias for this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Why something could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// The data is not a PDF file.
    NotPdf,
    /// The file is encrypted, and the password is not the right one.
    WrongPassword,
    /// The file breaks the format's rules. The text names the part concerned.
    Invalid(&'static str),
    /// The file uses a part of the format that this reader does not know.
    Unsupported(&'static str),
    /// The data is larger than [`Pdf::set_max_bytes`](crate::Pdf::set_max_bytes) allows.
    TooLarge,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotPdf => f.write_str("not a PDF file"),
            Error::WrongPassword => f.write_str("the file is encrypted with another password"),
            Error::Invalid(what) => write!(f, "invalid PDF: {what}"),
            Error::Unsupported(what) => write!(f, "unsupported PDF: {what}"),
            Error::TooLarge => f.write_str("the data exceeds the size limit"),
        }
    }
}

impl std::error::Error for Error {}
