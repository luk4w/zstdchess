use reqwest::blocking::Client;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};

pub type Reader = Box<dyn BufRead>;

/// Abre um caminho local ou uma URL HTTP(S) e descomprime em streaming.
/// Erros são impressos e devolvem None, para a lista seguir para a próxima fonte.
pub fn open(client: &Client, url: &str) -> Option<Reader> {
    let stream: Box<dyn Read> = if url.starts_with("http://") || url.starts_with("https://") {
        match client.get(url).send().and_then(|r| r.error_for_status()) {
            Ok(r) => Box::new(r),
            Err(e) => {
                println!("Failed to connect to {}: {}", url, e);
                return None;
            }
        }
    } else {
        match File::open(url) {
            Ok(f) => Box::new(f),
            Err(e) => {
                println!("Failed to open local file {}: {}", url, e);
                return None;
            }
        }
    };

    match zstd::Decoder::new(stream) {
        Ok(d) => Some(Box::new(BufReader::with_capacity(8 << 20, d))),
        Err(e) => {
            println!("ZSTD decoding failed for {}: {}", url, e);
            None
        }
    }
}

/// Primeiro byte não branco do fluxo, sem consumi-lo: '[' para PGN, '{' para JSONL.
pub fn first_byte(reader: &mut Reader) -> Option<u8> {
    loop {
        let buf = reader.fill_buf().ok()?;
        if buf.is_empty() {
            return None;
        }
        match buf
            .iter()
            .position(|b| !b.is_ascii_whitespace() && *b != 0xEF && *b != 0xBB && *b != 0xBF)
        {
            Some(i) => return Some(buf[i]),
            None => {
                let n = buf.len();
                reader.consume(n);
            }
        }
    }
}

/// Lê `first` (já aberta) e depois o resto (`rest`) das fontes em ordem, até `read` devolver true (pronto).
pub fn each(client: &Client, first: Reader, rest: &[String], mut read: impl FnMut(Reader) -> bool) {
    if read(first) {
        return;
    }
    for url in rest {
        if let Some(reader) = open(client, url) {
            if read(reader) {
                return;
            }
        }
    }
}
