use guild_session::server::wire::{read_frame, write_frame};
use std::io::{self, BufReader, Cursor};

#[test]
fn fragmented_frames_preserve_order_and_exact_body_boundaries() {
    let mut input = BufReader::with_capacity(
        3,
        &b"Content-Length: 4\r\n\r\n\xf0\x9f\x91\x8bContent-Length: 2\r\n\r\n{}"[..],
    );
    assert_eq!(read_frame(&mut input).unwrap().unwrap(), "👋".as_bytes());
    assert_eq!(read_frame(&mut input).unwrap().unwrap(), b"{}");
    assert_eq!(read_frame(&mut input).unwrap(), None);
}

#[test]
fn rejects_ambiguous_and_unbounded_lengths_before_reading_a_body() {
    let overlong_header = format!("Content-Length: {}1\r\n\r\n", "0".repeat(8192));
    for header in [
        "Content-Length: 1\n\n",
        "Content-Length: 1\r\n\n",
        "Content-Length: 1\r\nContent-Length: 1\r\n\r\n",
        "Content-Length: +1\r\n\r\n",
        "Content-Length: 1x\r\n\r\n",
        "Content-Length: 0\r\n\r\n",
        "Content-Length: 16777217\r\n\r\n",
        "Content-Length: 184467440737095516150\r\n\r\n",
        &overlong_header,
    ] {
        let mut read = Cursor::new(header.as_bytes());
        assert_eq!(
            read_frame(&mut read).unwrap_err().kind(),
            io::ErrorKind::InvalidData,
            "invalid header of {} bytes",
            header.len(),
        );
    }
}

#[test]
fn truncated_frame_is_not_clean_end_of_stream() {
    for bytes in [
        &b"Content-Len"[..],
        b"Content-Length: 2\r\n\r",
        b"Content-Length: 2\r\n\r\n{",
    ] {
        assert_eq!(
            read_frame(&mut Cursor::new(bytes)).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof,
        );
    }
}

#[test]
fn writer_uses_byte_length_and_rejects_oversize_before_writing_header() {
    let mut output = Vec::new();
    write_frame(&mut output, "é".as_bytes()).unwrap();
    assert_eq!(output, b"Content-Length: 2\r\n\r\n\xc3\xa9");

    output.clear();
    assert_eq!(
        write_frame(&mut output, &vec![b' '; 16 * 1024 * 1024 + 1])
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput,
    );
    assert!(output.is_empty());
}
