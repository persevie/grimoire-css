//! Bounded UTF-8 reading, with optional retained-source capacity admission.
use super::{GrimoireCssError, capture_budget::Reservation, input_limits::exceeded};
use std::io::{self, Read};

pub(super) fn read_utf8_limited(
    mut reader: impl Read,
    limit: usize,
    hint: usize,
    mut reservation: Option<&mut Reservation>,
) -> Result<String, GrimoireCssError> {
    let preferred = hint.min(limit);
    let mut capacity = match reservation.as_deref_mut() {
        Some(lease) => lease.reserve_capacity(0, preferred)?,
        None => preferred,
    };
    let mut bytes = Vec::with_capacity(capacity);
    let mut chunk = [0u8; 8192];
    while bytes.len() < limit {
        let available = chunk.len().min(limit - bytes.len());
        let count = match reader.read(&mut chunk[..available]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if count == 0 {
            return decode_utf8(bytes);
        }
        let needed = bytes.len() + count;
        if needed > capacity {
            let preferred = capacity.saturating_mul(2).max(needed).min(limit);
            capacity = match reservation.as_deref_mut() {
                Some(lease) => lease.reserve_capacity(needed, preferred)?,
                None => preferred,
            };
            bytes.reserve_exact(capacity - bytes.len());
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
    // The probe byte never enters captured content or a growing buffer.
    let mut probe = [0u8; 1];
    loop {
        match reader.read(&mut probe) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Ok(0) => return decode_utf8(bytes),
            Ok(_) => return Err(exceeded("input bytes", limit, (0, 0))),
            Err(error) => return Err(error.into()),
        }
    }
}

fn decode_utf8(bytes: Vec<u8>) -> Result<String, GrimoireCssError> {
    String::from_utf8(bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "stream did not contain valid UTF-8",
        )
        .into()
    })
}
