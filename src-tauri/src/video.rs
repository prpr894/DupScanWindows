use crate::{media::phash, model::Control};
use std::{
    ffi::OsStr,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Run only an absolute executable from PATH, never a binary found next to a selected video.
pub fn detect_ffmpeg() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|p| p.is_absolute())
        .map(|p| {
            p.join(if cfg!(windows) {
                "ffmpeg.exe"
            } else {
                "ffmpeg"
            })
        })
        .filter(|p| p.is_file())
        .find(|exe| {
            let mut cmd = command(exe);
            cmd.arg("-version");
            capture(cmd, false, &Control::default(), 4)
                .is_ok_and(|v| v.starts_with(b"ffmpeg version "))
        })
}

fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    cmd.stdin(Stdio::null());
    cmd
}

fn capture(
    mut cmd: Command,
    stderr: bool,
    control: &Control,
    timeout: u64,
) -> Result<Vec<u8>, String> {
    control.check()?;
    if stderr {
        cmd.stdout(Stdio::null()).stderr(Stdio::piped());
    } else {
        cmd.stdout(Stdio::piped()).stderr(Stdio::null());
    }
    let mut child = cmd.spawn().map_err(|e| format!("无法启动 FFmpeg · {e}"))?;
    let pipe: Box<dyn Read + Send> = if stderr {
        Box::new(child.stderr.take().unwrap())
    } else {
        Box::new(child.stdout.take().unwrap())
    };
    let done = std::sync::Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
    let done_signal = done.clone();
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let res = pipe.take(256 * 1024).read_to_end(&mut bytes).map(|_| bytes);
        *done_signal.0.lock().unwrap() = true;
        done_signal.1.notify_all();
        res
    });
    let start = Instant::now();
    let status = loop {
        if control.cancelled() || start.elapsed().as_secs() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            control.check()?;
            return Err("FFmpeg 处理超时".into());
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                // Wake immediately when the child closes its output pipe instead of sleeping 20 ms.
                let guard = done.0.lock().unwrap();
                if !*guard {
                    let _ = done.1.wait_timeout(guard, Duration::from_millis(2));
                }
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.to_string());
            }
        }
    };
    if !stderr && !status.success() {
        return Err("FFmpeg 未能解码视频".into());
    }
    let data = reader
        .join()
        .map_err(|_| "读取 FFmpeg 输出失败")?
        .map_err(|e| e.to_string())?;
    control.check()?;
    Ok(data)
}
fn duration(log: &str) -> Option<f64> {
    let mut parts = log
        .split_once("Duration: ")?
        .1
        .split(',')
        .next()?
        .trim()
        .split(':');
    let mut next = || parts.next()?.parse::<f64>().ok();
    let seconds = next()? * 3600. + next()? * 60. + next()?;
    (seconds.is_finite() && seconds > 0.).then_some(seconds)
}
fn input(cmd: &mut Command, path: &OsStr) {
    cmd.args([
        "-protocol_whitelist",
        "file",
        "-format_whitelist",
        "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,asf,flv,mpeg,mpegts",
        "-threads",
        "1",
        "-i",
    ])
    .arg(path);
}
pub(crate) fn frames(exe: &Path, path: &Path, control: &Control) -> Result<[u64; 5], String> {
    let mut probe = command(exe);
    probe.args(["-hide_banner", "-nostdin"]);
    input(&mut probe, path.as_os_str());
    let info = capture(probe, true, control, 12)?;
    let seconds = duration(&String::from_utf8_lossy(&info)).ok_or("无法读取视频时长")?;
    let mut hashes = [0; 5];
    for (slot, fraction) in hashes.iter_mut().zip([0.1, 0.3, 0.5, 0.7, 0.9]) {
        let mut cmd = command(exe);
        cmd.args([
            "-nostdin",
            "-v",
            "error",
            "-ss",
            &format!("{:.6}", seconds * fraction),
        ]);
        input(&mut cmd, path.as_os_str());
        cmd.args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-dn",
            "-vf",
            "scale=64:64:flags=area",
            "-threads",
            "1",
            "-pix_fmt",
            "gray",
            "-f",
            "rawvideo",
            "pipe:1",
        ]);
        let data = capture(cmd, false, control, 20)?;
        if data.len() != 4096 {
            return Err("视频过短或抽帧失败".into());
        }
        let gray = image::GrayImage::from_raw(64, 64, data).ok_or("无效视频帧")?;
        *slot = phash(&image::DynamicImage::ImageLuma8(gray));
    }
    Ok(hashes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_duration() {
        assert_eq!(duration("  Duration: 01:01:10.25, start: 0"), Some(3670.25));
        assert_eq!(duration("Duration: N/A, start: 0"), None);
    }
}
