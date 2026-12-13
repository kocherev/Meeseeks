use anyhow::Result;
use meeseeks_computer::{
    Files, MAX_FILE_BYTES, MAX_FILES, MAX_FRAME_BYTES, MAX_NAME_BYTES, MAX_OUTPUT_BYTES,
    MAX_SCRIPT_BYTES, MAX_TOTAL_BYTES, Request, Response, VERSION,
};

fn request() -> Request {
    Request {
        version: VERSION,
        script: "busybox cat sample.txt".into(),
        files: Files::from([("sample.txt".into(), "Hello ☕\n".into())]),
    }
}

#[test]
fn a_single_frame_preserves_newlines_and_exact_workspace_contents() -> Result<()> {
    let request = request();
    let frame = request.encode()?;
    assert_eq!(frame.last(), Some(&b'\n'));
    assert_eq!(frame.iter().filter(|&&c| c == b'\n').count(), 1);
    assert_eq!(Request::decode(&frame)?, request);
    let reply = Response {
        version: VERSION,
        status: 0,
        stdout: "Hello ☕\n".into(),
        stderr: "".into(),
        files: request.files,
    };
    assert_eq!(Response::decode(&reply.encode()?)?, reply);
    Ok(())
}

#[test]
fn maximal_escaped_reply_fits_the_transport_budget() -> Result<()> {
    let body = "\x01".repeat(MAX_TOTAL_BYTES / MAX_FILES);
    let reply = Response {
        version: VERSION,
        status: 0,
        stdout: "\x02".repeat(MAX_OUTPUT_BYTES),
        stderr: "\x03".repeat(MAX_OUTPUT_BYTES),
        files: (0..MAX_FILES)
            .map(|i| (format!("{i:0width$}", width = MAX_NAME_BYTES), body.clone()))
            .collect(),
    };
    let frame = reply.encode()?;
    assert!(frame.len() <= MAX_FRAME_BYTES);
    assert_eq!(Response::decode(&frame)?, reply);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_worker_can_respond_to_a_fragmented_request_without_waiting_for_eof() -> Result<()> {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        os::unix::net::UnixStream,
        time::Duration,
    };
    let (mut core, mut worker) = UnixStream::pair()?;
    let deadline = Some(Duration::from_secs(3));
    core.set_read_timeout(deadline)?;
    worker.set_read_timeout(deadline)?;
    let fake = std::thread::spawn(move || -> Result<()> {
        let mut line = vec![];
        BufReader::new((&worker).take(MAX_FRAME_BYTES as u64)).read_until(b'\n', &mut line)?;
        let req = Request::decode(&line)?;
        let reply = Response {
            version: VERSION,
            status: 0,
            stdout: req.files["sample.txt"].clone(),
            stderr: String::new(),
            files: Files::new(),
        };
        worker.write_all(&reply.encode()?)?;
        Ok(())
    });
    for chunk in request().encode()?.chunks(3) {
        core.write_all(chunk)?;
    }
    let mut frame = vec![];
    core.take(MAX_FRAME_BYTES as u64 + 1)
        .read_to_end(&mut frame)?;
    fake.join().unwrap()?;
    let response = Response::decode(&frame)?;
    assert_eq!(response.stdout, "Hello ☕\n");
    assert!(response.files.is_empty());
    Ok(())
}

#[test]
fn unknown_fields_duplicates_and_ambiguous_framing_are_rejected() -> Result<()> {
    let frame = request().encode()?;
    for malformed in [
        frame[..frame.len() - 1].to_vec(),
        frame.repeat(2),
        vec![0; MAX_FRAME_BYTES + 1],
        b"{\"version\":2,\"script\":\"x\",\"files\":{}}\n".to_vec(),
        b"{\"version\":1,\"script\":\"x\",\"files\":{},\"agent\":\"other\"}\n".to_vec(),
        b"{\"version\":1,\"script\":\"x\",\"files\":{\"a\":\"1\",\"a\":\"2\"}}\n".to_vec(),
        b"{\"version\":1,\"script\":\"x\",\"script\":\"y\",\"files\":{}}\n".to_vec(),
    ] {
        assert!(Request::decode(&malformed).is_err());
    }
    assert!(Response::decode(&frame).is_err());
    Ok(())
}

#[test]
fn names_sizes_and_file_totals_are_checked_before_sending() {
    let mut run = request();
    for name in [
        "",
        ".",
        "..",
        "../x",
        "a/b",
        "/abs",
        "dir\\x",
        ".dot",
        "x y",
        "-x",
        "x\0",
        "x\n",
        "☕",
        &"a".repeat(MAX_NAME_BYTES + 1),
    ] {
        run.files = Files::from([(name.into(), "data".into())]);
        assert!(run.encode().is_err(), "{name:?}");
    }
    run.files = Files::from([("0".repeat(MAX_NAME_BYTES), "é".repeat(MAX_FILE_BYTES / 2))]);
    run.script = "é".repeat(MAX_SCRIPT_BYTES / 2);
    assert!(run.validate().is_ok());
    run.script.push('x');
    assert!(run.validate().is_err());
    for script in ["", " \n", "x\0"] {
        run.script = script.into();
        assert!(run.validate().is_err());
    }
    run.script = "x".into();
    run.files.values_mut().next().unwrap().push('y');
    assert!(run.validate().is_err());
    run.files = (0..MAX_FILES)
        .map(|i| (i.to_string(), "a".repeat(MAX_TOTAL_BYTES / MAX_FILES)))
        .collect();
    assert!(run.validate().is_ok());
    run.files.get_mut("0").unwrap().push('x');
    assert!(run.validate().is_err());
    run.files = (0..=MAX_FILES)
        .map(|i| (i.to_string(), String::new()))
        .collect();
    assert!(run.validate().is_err());
    run.files = Files::from([("a".into(), "\0".into())]);
    assert!(run.validate().is_err());
}

#[test]
fn a_failure_can_report_diagnostics_but_never_replace_the_workspace() -> Result<()> {
    let mut reply = Response {
        version: VERSION,
        status: 1,
        stdout: String::new(),
        stderr: "Failed".into(),
        files: request().files,
    };
    assert!(reply.encode().is_err());
    reply.files.clear();
    assert_eq!(Response::decode(&reply.encode()?)?, reply);
    reply.status = 0;
    reply.stdout = "é".repeat(MAX_OUTPUT_BYTES / 2);
    reply.stderr = reply.stdout.clone();
    assert!(reply.validate().is_ok());
    reply.stderr.push('x');
    assert!(reply.validate().is_err());
    reply.stderr.clear();
    reply.stdout.push('x');
    assert!(reply.validate().is_err());
    Ok(())
}
