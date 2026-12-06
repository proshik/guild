//! Bounded Content-Length framing, independent of the JSON-RPC envelope.

use std::io::{self, BufRead, Read, Write};

pub(super) const MAX_HEADER: usize = 8 * 1024;
pub(super) const MAX_BODY: usize = 16 * 1024 * 1024;
const CONTENT_LENGTH: &[u8] = b"Content-Length: ";

/// Read the length without allocating a body, so callers can reserve its byte budget.
/// `None` is a clean EOF before the next frame starts.
pub fn read_length(input: &mut impl BufRead) -> io::Result<Option<usize>> {
    let mut limited = input.take((MAX_HEADER + 1) as u64);
    let mut line = Vec::with_capacity(64);
    if !header_line(&mut limited, &mut line)? {
        return Ok(None);
    }
    let digits = line
        .get(..line.len() - 2)
        .and_then(|line| line.split_at_checked(CONTENT_LENGTH.len()))
        .filter(|(prefix, _)| prefix.eq_ignore_ascii_case(CONTENT_LENGTH))
        .map(|(_, digits)| digits)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "expected Content-Length"))?;
    let length = digits
        .iter()
        .try_fold(0usize, |length, &digit| {
            (digit.is_ascii_digit())
                .then(|| length * 10 + usize::from(digit - b'0'))
                .filter(|&length| length <= MAX_BODY)
        })
        .filter(|&length| length > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid frame length"))?;

    line.clear();
    if !header_line(&mut limited, &mut line)? {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if line != b"\r\n" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected frame header terminator",
        ));
    }
    Ok(Some(length))
}

fn header_line(input: &mut io::Take<&mut impl BufRead>, line: &mut Vec<u8>) -> io::Result<bool> {
    if input.read_until(b'\n', line)? == 0 {
        return Ok(false);
    }
    if input.limit() == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame header too long",
        ));
    }
    if !line.ends_with(b"\n") {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if !line.ends_with(b"\r\n") {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected CRLF"));
    }
    Ok(true)
}

/// Read one complete frame, preserving any bytes of the next frame in `input`.
pub fn read_frame(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let Some(length) = read_length(input)? else {
        return Ok(None);
    };
    let mut body = vec![0; length];
    input.read_exact(&mut body)?;
    Ok(Some(body))
}

/// Write one frame. An error after writing starts makes the stream unusable.
pub fn write_frame(output: &mut impl Write, body: &[u8]) -> io::Result<()> {
    if !(1..=MAX_BODY).contains(&body.len()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid frame length",
        ));
    }
    write!(output, "Content-Length: {}\r\n\r\n", body.len())?;
    output.write_all(body)
}
