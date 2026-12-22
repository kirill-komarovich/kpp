use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub struct Output {
    pub stdout: String,
    pub code: Option<i32>,
}

pub fn run(argv: &[String], cwd: Option<&Path>, deadline: Instant) -> Result<Output, String> {
    let (program, args) = argv.split_first().ok_or("run needs a program")?;
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("couldn't run {program}: {e}"))?;
    let mut pipe = child.stdout.take().expect("stdout is piped");
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = vec![];
        let read = pipe.read_to_end(&mut bytes).map(|_| bytes);
        sender.send(read)
    });
    let left = deadline.saturating_duration_since(Instant::now());
    let read = receiver.recv_timeout(left);
    while read.is_ok() && Instant::now() < deadline {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            let bytes = read.expect("checked").map_err(|e| e.to_string())?;
            let stdout = String::from_utf8_lossy(&bytes).trim_end().to_string();
            return Ok(Output {
                stdout,
                code: status.code(),
            });
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    child
        .kill()
        .and_then(|()| child.wait())
        .map_err(|e| e.to_string())?;
    Err(format!("{program} took too long"))
}
