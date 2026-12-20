//! Minimal Protobuf wire encoder/decoder for Doubao WebSocket frames.

#[derive(Debug, Clone, Default)]
pub struct WsRequest<'a> {
    pub appkey: &'a str,
    pub namespace: &'a str,
    pub event: &'a str,
    pub payload: &'a str,
    pub audio: &'a [u8],
    pub task_id: &'a str,
    pub seq_id: u64,
}

impl WsRequest<'_> {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.payload.len() + self.audio.len() + 64);
        for (field, value) in [
            (2, self.appkey),
            (3, self.namespace),
            (5, self.event),
            (6, self.payload),
            (8, self.task_id),
        ] {
            if !value.is_empty() {
                encode_field_bytes(&mut out, field, value.as_bytes());
            }
        }
        if !self.audio.is_empty() {
            encode_field_bytes(&mut out, 7, self.audio);
        }
        if self.seq_id != 0 {
            encode_field_varint(&mut out, 9, self.seq_id);
        }
        out
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WsResponse {
    pub task_id: String,
    pub event: String,
    pub status_code: u64,
    pub status_text: String,
    pub payload: String,
    pub seq_id: u64,
}

impl WsResponse {
    pub fn decode(data: &[u8]) -> Result<Self, &'static str> {
        let mut resp = Self::default();
        let mut idx = 0usize;
        while idx < data.len() {
            let key = decode_varint(data, &mut idx)?;
            let field = key >> 3;
            let wire_type = key & 0x07;
            match wire_type {
                0 => {
                    let val = decode_varint(data, &mut idx)?;
                    match field {
                        5 => resp.status_code = val,
                        9 => resp.seq_id = val,
                        _ => {}
                    }
                }
                1 => {
                    idx = idx
                        .checked_add(8)
                        .filter(|&end| end <= data.len())
                        .ok_or("truncated protobuf fixed64")?;
                }
                2 => {
                    let len = usize::try_from(decode_varint(data, &mut idx)?)
                        .map_err(|_| "protobuf length overflow")?;
                    let end = idx
                        .checked_add(len)
                        .filter(|&end| end <= data.len())
                        .ok_or("truncated protobuf length-delimited field")?;
                    let slice = &data[idx..end];
                    idx = end;
                    match field {
                        1 => resp.task_id = String::from_utf8_lossy(slice).into_owned(),
                        4 => resp.event = String::from_utf8_lossy(slice).into_owned(),
                        6 => resp.status_text = String::from_utf8_lossy(slice).into_owned(),
                        7 => resp.payload = String::from_utf8_lossy(slice).into_owned(),
                        _ => {}
                    }
                }
                5 => {
                    idx = idx
                        .checked_add(4)
                        .filter(|&end| end <= data.len())
                        .ok_or("truncated protobuf fixed32")?;
                }
                _ => return Err("unsupported protobuf wire type"),
            }
        }
        Ok(resp)
    }
}

fn encode_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            out.push(byte | 0x80);
        } else {
            out.push(byte);
            return;
        }
    }
}

fn encode_field_bytes(out: &mut Vec<u8>, field: u64, value: &[u8]) {
    encode_varint(out, (field << 3) | 2);
    encode_varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

fn encode_field_varint(out: &mut Vec<u8>, field: u64, value: u64) {
    encode_varint(out, field << 3);
    encode_varint(out, value);
}

fn decode_varint(data: &[u8], idx: &mut usize) -> Result<u64, &'static str> {
    let mut shift = 0u32;
    let mut value = 0u64;
    loop {
        let byte = *data.get(*idx).ok_or("truncated protobuf varint")?;
        *idx += 1;
        value |= ((byte & 0x7f) as u64) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
        if shift >= 64 {
            return Err("protobuf varint overflow");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_request_and_decodes_response() {
        let req = WsRequest {
            appkey: "abc",
            namespace: "ASR",
            event: "StartTask",
            payload: r#"{"ok":true}"#,
            audio: &[1, 2, 3],
            task_id: "t1",
            seq_id: 7,
        };
        let bytes = req.encode();
        assert!(!bytes.is_empty());

        let mut resp_bytes = Vec::new();
        encode_field_bytes(&mut resp_bytes, 1, b"t1");
        encode_field_bytes(&mut resp_bytes, 4, b"SessionFinished");
        encode_field_varint(&mut resp_bytes, 5, 200);
        encode_field_bytes(&mut resp_bytes, 6, b"ok");
        encode_field_bytes(&mut resp_bytes, 7, br#"{"results":[{"text":"hi"}]}"#);
        encode_field_varint(&mut resp_bytes, 9, 42);

        let resp = WsResponse::decode(&resp_bytes).expect("decode");
        assert_eq!(resp.task_id, "t1");
        assert_eq!(resp.event, "SessionFinished");
        assert_eq!(resp.status_code, 200);
        assert_eq!(resp.status_text, "ok");
        assert_eq!(resp.seq_id, 42);
    }

    #[test]
    fn rejects_overflowing_length_without_panic() {
        // Field 4 (wire type 2) with length = u64::MAX
        let mut bad = vec![(4u8 << 3) | 2];
        bad.extend_from_slice(&[0xff; 9]);
        bad.push(0x01);
        assert!(WsResponse::decode(&bad).is_err());
    }
}
