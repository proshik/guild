use guild_session::SessionId;
use serde::Deserialize;
use std::io::{self, BufRead, Read};
use uuid::Uuid;

const MAX_HEADER: u64 = 8 * 1024;
const MAX_BODY: usize = 16 * 1024 * 1024;

#[derive(Deserialize)]
pub(crate) struct Hook {
    pub guild_session: SessionId,
    pub guild_runtime: Uuid,
    pub session_id: Option<String>,
    pub codex_session: Option<String>,
    pub oc_session: Option<String>,
    pub hook_event_name: Option<String>,
    pub opencode_event: Option<String>,
    pub agent_id: Option<String>,
}

pub(crate) fn read(input: &mut impl BufRead) -> Result<Hook, u16> {
    let mut headers = input.take(MAX_HEADER);
    let mut line = String::new();
    read_header(&mut headers, &mut line).map_err(|_| 400u16)?;
    if line != "POST /hook HTTP/1.1\r\n" && line != "POST /hook HTTP/1.0\r\n" {
        return Err(404);
    }
    let mut length = None;
    loop {
        line.clear();
        read_header(&mut headers, &mut line).map_err(|_| 400u16)?;
        if line == "\r\n" {
            break;
        }
        let (name, value) = line.split_once(':').ok_or(400u16)?;
        if name.eq_ignore_ascii_case("content-length") {
            if length.is_some() {
                return Err(400);
            }
            length = Some(value.trim().parse::<usize>().map_err(|_| 400u16)?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(400);
        }
    }
    let length = length.ok_or(411u16)?;
    if length > MAX_BODY {
        return Err(413);
    }
    let mut body = input.take(length as u64);
    let hook = serde_json::from_reader(&mut body).map_err(|_| 403u16)?;
    if body.limit() != 0 {
        return Err(400);
    }
    Ok(hook)
}

fn read_header(input: &mut io::Take<&mut impl BufRead>, line: &mut String) -> io::Result<()> {
    input.read_line(line)?;
    if input.limit() == 0 || !line.ends_with("\r\n") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}
