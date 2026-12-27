use crate::model::Control;
use std::{
    cell::RefCell,
    fs::File,
    io::{Read, Seek, SeekFrom},
};

pub(crate) const BLOCK: usize = 4096;
pub(crate) const SAMPLE: usize = BLOCK * 3;
const READ_CHUNK: usize = 1024 * 1024;

thread_local! {
    static READ_BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// The three 4 KiB windows never overlap. Small files are also their own complete digest.
pub(crate) fn partial(file: &mut File, size: u64) -> Result<[u8; 32], String> {
    let mut buf = [0_u8; SAMPLE];
    let length = size.min(SAMPLE as u64) as usize;
    if size <= SAMPLE as u64 {
        file.read_exact(&mut buf[..length])
            .map_err(|e| e.to_string())?;
    } else {
        let n = BLOCK as u64;
        for (i, start) in [0, (size - n) / 2, size - n].into_iter().enumerate() {
            if i != 0 {
                file.seek(SeekFrom::Start(start))
                    .map_err(|e| e.to_string())?;
            }
            file.read_exact(&mut buf[i * BLOCK..(i + 1) * BLOCK])
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(*blake3::hash(&buf[..length]).as_bytes())
}
pub(crate) fn full(file: &mut File, control: &Control, track: bool) -> Result<[u8; 32], String> {
    full_inspect(file, control, track, |_| {})
}
pub(crate) fn full_inspect(
    file: &mut File,
    control: &Control,
    track: bool,
    mut on_first_chunk: impl FnMut(&[u8]),
) -> Result<[u8; 32], String> {
    let mut hasher = blake3::Hasher::new();
    READ_BUF.with(|cell| {
        let mut buf = cell.borrow_mut();
        if buf.len() != READ_CHUNK {
            buf.resize(READ_CHUNK, 0);
        }
        let mut first = true;
        loop {
            control.check()?;
            let n = file.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            if first {
                first = false;
                on_first_chunk(&buf[..n]);
            }
            hasher.update(&buf[..n]);
            if track {
                control.add_read_bytes(n as u64);
            }
        }
        Ok(*hasher.finalize().as_bytes())
    })
}
