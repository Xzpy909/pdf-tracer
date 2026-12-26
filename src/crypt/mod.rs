//! Decryption with the standard security handler (PDF 32000-2, 7.6).

mod aes;
mod hash;

use crate::error::{Error, Result};
use crate::object::{Dict, Object, Ref};
use aes::Aes;
use hash::{md5, sha256, sha384, sha512};

/// Makes short passwords 32 bytes long.
const PADDING: [u8; 32] = [
    0x28, 0xbf, 0x4e, 0x5e, 0x4e, 0x75, 0x8a, 0x41, 0x64, 0x00, 0x4e, 0x56, 0xff, 0xfa, 0x01, 0x08,
    0x2e, 0x2e, 0x00, 0xb6, 0xd0, 0x68, 0x3e, 0x80, 0x2f, 0x0c, 0xa9, 0xfe, 0x64, 0x53, 0x69, 0x7a,
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Method {
    None,
    Rc4,
    Aes128,
    Aes256,
}

/// Decrypts the parts of a file.
#[derive(Debug)]
pub struct Decryptor {
    key: Vec<u8>,
    strings: Method,
    streams: Method,
    files: Method,
    encrypts_metadata: bool,
    /// The dictionary that the methods are from.
    dict: Dict,
}

/// The dictionary `Encrypt`.
struct Settings<'a> {
    revision: i64,
    /// In bytes.
    key_length: usize,
    owner: &'a [u8],
    user: &'a [u8],
    permissions: i64,
    encrypts_metadata: bool,
    /// The first part of the ID of the file.
    id: &'a [u8],
}

impl Decryptor {
    /// Checks the password, which can be that of the user or the owner. The dictionary must not have
    /// references.
    pub fn new(dict: &Dict, id: &[u8], password: &str) -> Result<Self> {
        if dict.get("Filter").as_name().is_some_and(|name| name != "Standard") {
            return Err(Error::Unsupported("encryption without a password"));
        }
        let version = dict.get("V").as_integer().unwrap_or(0);
        let key_length = match (version, dict.get("Length").as_integer()) {
            (1, _) => 5,
            (4, _) => 16,
            (_, Some(bits @ 40..=128)) => bits as usize / 8,
            // Some files give the number of bytes.
            (_, Some(bytes @ 5..=16)) => bytes as usize,
            _ => 5,
        };
        let name = |key| dict.get(key).as_name();
        let streams = name("StmF").unwrap_or("Identity");
        let [strings, streams, files] = match version {
            1 | 2 => [Method::Rc4; 3],
            4 | 5 => [
                method(dict, name("StrF").unwrap_or("Identity"))?,
                method(dict, streams)?,
                method(dict, name("EFF").unwrap_or(streams))?,
            ],
            _ => return Err(Error::Unsupported("encryption method")),
        };
        let settings = Settings {
            revision: dict.get("R").as_integer().unwrap_or(0),
            key_length,
            owner: dict.get("O").as_string().unwrap_or(&[]),
            user: dict.get("U").as_string().unwrap_or(&[]),
            permissions: dict.get("P").as_integer().unwrap_or(0),
            encrypts_metadata: dict.get("EncryptMetadata").as_bool().unwrap_or(true),
            id,
        };
        let key = match settings.revision {
            2..=4 => settings.old_key(password)?,
            5 | 6 => settings.new_key(password, dict)?,
            _ => return Err(Error::Unsupported("encryption method")),
        };
        let encrypts_metadata = settings.encrypts_metadata;
        Ok(Decryptor { key, strings, streams, files, encrypts_metadata, dict: dict.clone() })
    }

    /// Decrypts all strings in an object.
    pub fn strings(&self, object: &mut Object, id: Ref) {
        match object {
            Object::String(data) => *data = self.decrypt(self.strings, data, id),
            Object::Array(objects) => {
                objects.iter_mut().for_each(|object| self.strings(object, id))
            }
            Object::Dict(dict) => self.dict_strings(dict, id),
            Object::Stream(stream) => self.dict_strings(&mut stream.dict, id),
            _ => {}
        }
    }

    fn dict_strings(&self, dict: &mut Dict, id: Ref) {
        dict.0.values_mut().for_each(|object| self.strings(object, id));
    }

    /// Decrypts the data of a stream. `filter` names the method if it is not the usual one.
    pub fn stream(&self, dict: &Dict, data: &[u8], id: Ref, filter: Option<&str>) -> Vec<u8> {
        let method = match filter {
            Some(filter) => method(&self.dict, filter).unwrap_or(self.streams),
            None if dict.is_type("XRef") => Method::None,
            None if dict.is_type("Metadata") && !self.encrypts_metadata => Method::None,
            None if dict.is_type("EmbeddedFile") => self.files,
            None => self.streams,
        };
        self.decrypt(method, data, id)
    }

    fn decrypt(&self, method: Method, data: &[u8], id: Ref) -> Vec<u8> {
        let object_key = |salt: &[u8]| {
            let number = &id.number.to_le_bytes()[..3];
            let hash = md5(&[&self.key, number, &id.generation.to_le_bytes(), salt].concat());
            hash[..(self.key.len() + 5).min(16)].to_vec()
        };
        match method {
            Method::None => data.to_vec(),
            Method::Rc4 => rc4(&object_key(b""), data),
            Method::Aes128 => {
                // The key can only be shorter in damaged files.
                let mut key = object_key(b"sAlT");
                key.resize(16, 0);
                Aes::new(&key).decrypt_padded(data)
            }
            Method::Aes256 => {
                let mut key = self.key.clone();
                key.resize(32, 0);
                Aes::new(&key).decrypt_padded(data)
            }
        }
    }
}

/// Finds the method that a filter for encryption uses.
fn method(dict: &Dict, name: &str) -> Result<Method> {
    if name == "Identity" {
        return Ok(Method::None);
    }
    let filter = dict.get("CF").as_dict().and_then(|filters| filters.get(name).as_dict());
    match filter.map(|filter| filter.get("CFM").as_name().unwrap_or("None")) {
        Some("None") => Ok(Method::None),
        Some("V2") => Ok(Method::Rc4),
        Some("AESV2") => Ok(Method::Aes128),
        Some("AESV3") => Ok(Method::Aes256),
        _ => Err(Error::Unsupported("encryption method")),
    }
}

impl Settings<'_> {
    /// Makes the key up to PDF 1.7.
    fn old_key(&self, password: &str) -> Result<Vec<u8>> {
        // The encoding for text is about the same as Latin-1.
        let password: Vec<u8> = password.chars().map(|c| u8::try_from(c).unwrap_or(b'?')).collect();
        let password = padded(&password);
        self.user_key(&password)
            .or_else(|| self.user_key(&self.user_password(&password)))
            .ok_or(Error::WrongPassword)
    }

    /// Makes the key with the password of the user, if it is right.
    fn user_key(&self, password: &[u8]) -> Option<Vec<u8>> {
        let owner = self.owner.get(..32).unwrap_or(self.owner);
        let permissions = (self.permissions as u32).to_le_bytes();
        let has_plain_metadata = self.revision >= 4 && !self.encrypts_metadata;
        let end: &[u8] = if has_plain_metadata { &[0xff; 4] } else { &[] };
        let mut hash = md5(&[&padded(password), owner, &permissions, self.id, end].concat());
        if self.revision >= 3 {
            for _ in 0..50 {
                hash = md5(&hash[..self.key_length]);
            }
        }
        let key = hash[..self.key_length].to_vec();
        let (check, count) = match self.revision {
            2 => (rc4(&key, &PADDING), 32),
            _ => {
                let hash = md5(&[&PADDING, self.id].concat());
                (rc4_rounds(&key, &hash, 0..20), 16)
            }
        };
        (self.user.get(..count)? == check).then_some(key)
    }

    /// Finds the password of the user with that of the owner.
    fn user_password(&self, owner_password: &[u8]) -> Vec<u8> {
        let mut hash = md5(owner_password);
        if self.revision >= 3 {
            for _ in 0..50 {
                hash = md5(&hash);
            }
        }
        let key = &hash[..self.key_length];
        let owner = self.owner.get(..32).unwrap_or(self.owner);
        match self.revision {
            2 => rc4(key, owner),
            _ => rc4_rounds(key, owner, (0..20).rev()),
        }
    }

    /// Makes the key from PDF 2.0 on.
    fn new_key(&self, password: &str, dict: &Dict) -> Result<Vec<u8>> {
        let password = password.as_bytes();
        let password = &password[..password.len().min(127)];
        let user = self.user.get(..48).ok_or(Error::Invalid("encryption"))?;
        for (check, wrapped, user) in
            [(self.user, dict.get("UE"), &[][..]), (self.owner, dict.get("OE"), user)]
        {
            let check = check.get(..48).ok_or(Error::Invalid("encryption"))?;
            if self.hash(password, &check[32..40], user) == check[..32] {
                let wrapped = wrapped.as_string().and_then(|key| key.get(..32));
                let mut key = wrapped.ok_or(Error::Invalid("encryption"))?.to_vec();
                Aes::new(&self.hash(password, &check[40..], user)).decrypt(&[0; 16], &mut key);
                return Ok(key);
            }
        }
        Err(Error::WrongPassword)
    }

    fn hash(&self, password: &[u8], salt: &[u8], user: &[u8]) -> Vec<u8> {
        let mut key = sha256(&[password, salt, user].concat());
        if self.revision < 6 {
            return key;
        }
        let mut round = 0;
        loop {
            let mut data = [password, &key, user].concat().repeat(64);
            let start = std::array::from_fn(|i| key[16 + i]);
            Aes::new(&key[..16]).encrypt(&start, &mut data);
            // The number that the first 16 bytes make, modulo 3.
            key = match data[..16].iter().map(|&byte| u32::from(byte)).sum::<u32>() % 3 {
                0 => sha256(&data),
                1 => sha384(&data),
                _ => sha512(&data),
            };
            round += 1;
            let last = data.last().copied().unwrap_or(0);
            if round >= 64 && u32::from(last) <= round - 32 {
                key.truncate(32);
                return key;
            }
        }
    }
}

fn padded(password: &[u8]) -> Vec<u8> {
    password.iter().chain(&PADDING).copied().take(32).collect()
}

fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut state: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(state[i]).wrapping_add(key[i % key.len()]);
        state.swap(i, j.into());
    }
    let (mut i, mut j) = (0u8, 0u8);
    let encrypt = |&byte: &u8| {
        i = i.wrapping_add(1);
        j = j.wrapping_add(state[usize::from(i)]);
        state.swap(i.into(), j.into());
        byte ^ state[usize::from(state[usize::from(i)].wrapping_add(state[usize::from(j)]))]
    };
    data.iter().map(encrypt).collect()
}

/// Encrypts several times. Each round changes the key.
fn rc4_rounds(key: &[u8], data: &[u8], rounds: impl Iterator<Item = u8>) -> Vec<u8> {
    rounds.fold(data.to_vec(), |data, round| {
        let key: Vec<u8> = key.iter().map(|byte| byte ^ round).collect();
        rc4(&key, &data)
    })
}
