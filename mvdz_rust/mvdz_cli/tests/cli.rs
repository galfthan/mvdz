use anyhow::Context as _;
use pretty_assertions::assert_eq;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_mvdz");

fn vector(name: &str) -> anyhow::Result<Vec<u8>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../vectors")
        .join(name);
    Ok(std::fs::read(path)?)
}

fn demo(name: &str) -> anyhow::Result<Vec<u8>> {
    let mut demo = Vec::new();
    mvdz::Decoder::new(&vector(name)?[..])?.read_to_end(&mut demo)?;
    Ok(demo)
}

fn gzip(body: &[u8]) -> Vec<u8> {
    [&[0x1f, 0x8b, 8, 0][..], body].concat()
}

fn temp_dir(test: &str) -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("mvdz-cli-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn run(args: &[&Path]) -> anyhow::Result<std::process::Output> {
    Ok(Command::new(BIN).args(args).output()?)
}

#[test]
fn non_demos_round_trip() -> anyhow::Result<()> {
    let dir = temp_dir("notdemo")?;
    let raw = demo("duel.normal.mvdz")?;
    let cases = [
        Vec::new(),
        b"# not a demo\njust some text\n".repeat(100),
        b"II*\x00\x08\x00\x00\x00".repeat(200),
        gzip(&raw),
    ];
    for bytes in &cases {
        let input = dir.join("input");
        let output = dir.join("output.mvdz");
        let result = dir.join("result");
        std::fs::write(&input, bytes)?;
        assert!(
            run(&[Path::new("-f"), Path::new("-o"), &output, &input])?
                .status
                .success()
        );
        assert!(
            run(&[Path::new("-df"), Path::new("-o"), &result, &output])?
                .status
                .success()
        );
        assert_eq!(std::fs::read(&result)?, *bytes);
    }
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn closed_stdout_is_quiet() -> anyhow::Result<()> {
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vectors");
    let duel = vectors.join("duel.normal.mvdz");
    let dir = temp_dir("pipe")?;
    let raw = dir.join("duel.mvd");
    std::fs::write(&raw, demo("duel.normal.mvdz")?)?;
    let infos: Vec<&Path> = Vec::from_fn(2000, |_| duel.as_path());
    let cases: Vec<Vec<&Path>> = vec![
        [&[Path::new("-l")][..], &infos].concat(),
        vec![Path::new("-dc"), &duel],
        vec![Path::new("-c"), &raw],
    ];
    for args in &cases {
        let mut child = Command::new(BIN)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut buffer = [0u8; 16];
        let mut stdout = child.stdout.take().context("a piped stdout")?;
        stdout.read_exact(&mut buffer).ok();
        drop(stdout);
        let outcome = child.wait_with_output()?;
        let stderr = String::from_utf8_lossy(&outcome.stderr);
        assert!(
            outcome.status.success(),
            "{:?}: {:?} {stderr}",
            args[0],
            outcome.status
        );
        assert!(stderr.is_empty(), "{:?}: {stderr}", args[0]);
    }
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

#[test]
fn outputs_named_after_inputs() -> anyhow::Result<()> {
    let dir = temp_dir("names")?;
    let raw = demo("duel.normal.mvdz")?;
    let (demo_a, demo_b) = (dir.join("a.mvd"), dir.join("b.MVD"));
    std::fs::write(&demo_a, &raw)?;
    std::fs::write(&demo_b, &raw)?;
    let outcome = run(&[Path::new("-T2"), &demo_a, &demo_b])?;
    assert!(outcome.status.success(), "{outcome:?}");
    let (file_a, file_b) = (dir.join("a.mvdz"), dir.join("b.mvdz"));
    assert_eq!(std::fs::read(&file_a)?, std::fs::read(&file_b)?);
    assert!(demo_a.exists() && demo_b.exists(), "inputs are kept");

    let outcome = run(&[Path::new("-d"), &file_a, &file_b])?;
    assert_eq!(outcome.status.code(), Some(1), "{outcome:?}");
    assert!(String::from_utf8_lossy(&outcome.stderr).contains("exists (-f overwrites)"));
    assert_eq!(std::fs::read(dir.join("b.mvd"))?, raw);
    std::fs::write(&demo_a, b"old")?;
    let outcome = run(&[Path::new("-df"), &file_a])?;
    assert!(outcome.status.success(), "{outcome:?}");
    assert_eq!(std::fs::read(&demo_a)?, raw);

    let outcome = run(&[Path::new("-df"), Path::new("--rm"), &file_b])?;
    assert!(outcome.status.success(), "{outcome:?}");
    assert_eq!(std::fs::read(dir.join("b.mvd"))?, raw);
    assert!(!file_b.exists(), "--rm deleted the input");

    let bin_output = dir.join("x.bin");
    let outcome = run(&[Path::new("-o"), &bin_output, &demo_a])?;
    assert!(outcome.status.success(), "{outcome:?}");
    assert_eq!(std::fs::read(&bin_output)?, std::fs::read(&file_a)?);
    let outcome = run(&[Path::new("-o"), &bin_output, &demo_a])?;
    assert_eq!(outcome.status.code(), Some(1), "{outcome:?}");

    let outcome = run(&[Path::new("-d"), &bin_output])?;
    assert_eq!(outcome.status.code(), Some(1), "{outcome:?}");
    assert!(String::from_utf8_lossy(&outcome.stderr).contains("not named *.mvdz"));
    let demo_a_upper = dir.join("a.MVD");
    std::fs::write(&demo_a_upper, &raw)?;
    std::fs::remove_file(&file_a)?;
    let outcome = run(&[&demo_a, &demo_a_upper])?;
    assert_eq!(outcome.status.code(), Some(1), "{outcome:?}");
    assert!(String::from_utf8_lossy(&outcome.stderr).contains("is also the output of"));
    assert!(file_a.exists(), "the first of the two was written");
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}

/// Creating the output would truncate the input.
#[test]
fn output_equal_to_input_is_refused() -> anyhow::Result<()> {
    let dir = temp_dir("same")?;
    let input = dir.join("same.mvd");
    let raw = demo("duel.normal.mvdz")?;
    std::fs::write(&input, &raw)?;
    let outcome = run(&[Path::new("-f"), Path::new("-o"), &input, &input])?;
    assert_eq!(outcome.status.code(), Some(1), "{outcome:?}");
    assert!(String::from_utf8_lossy(&outcome.stderr).contains("is the input"));
    assert_eq!(std::fs::read(&input)?, raw);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn output_linked_to_input_keeps_the_input() -> anyhow::Result<()> {
    let dir = temp_dir("linked")?;
    let input = dir.join("linked.mvd");
    let output = dir.join("linked.mvdz");
    let raw = demo("duel.normal.mvdz")?;
    std::fs::write(&input, &raw)?;
    std::fs::hard_link(&input, &output)?;
    let outcome = run(&[Path::new("-f"), &input])?;
    assert_eq!(outcome.status.code(), Some(0), "{outcome:?}");
    assert_eq!(std::fs::read(&input)?, raw);
    assert_eq!(std::fs::read(&output)?, vector("duel.normal.mvdz")?);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// `prlimit --nproc=1` refuses every new thread.
#[cfg(target_os = "linux")]
#[test]
fn refused_threads_do_not_fail() -> anyhow::Result<()> {
    let dir = temp_dir("threads")?;
    let file = dir.join("duel.mvdz");
    std::fs::write(&file, vector("duel.normal.mvdz")?)?;

    let outcome = Command::new("prlimit")
        .arg("--nproc=1")
        .arg(BIN)
        .arg("-d")
        .arg(&file)
        .output()?;

    assert_eq!(outcome.status.code(), Some(0), "{outcome:?}");
    assert_eq!(
        std::fs::read(dir.join("duel.mvd"))?,
        demo("duel.normal.mvdz")?
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

/// `claims` has a wrong duration and SHA-256: `-d` accepts it, `-t` does not.
#[test]
fn test_checks_the_claims() -> anyhow::Result<()> {
    let dir = temp_dir("verify")?;
    let vectors = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vectors");
    let (good, claims, corrupt) = (
        vectors.join("duel.normal.mvdz"),
        vectors.join("claims.mvdz"),
        vectors.join("hostile-crc.mvdz"),
    );
    let output = dir.join("claims.mvd");
    assert!(
        run(&[Path::new("-d"), Path::new("-o"), &output, &claims])?
            .status
            .success()
    );
    let outcome = run(&[Path::new("-tv"), &good])?;
    assert!(outcome.status.success(), "{outcome:?}");
    assert_eq!(
        String::from_utf8_lossy(&outcome.stderr),
        format!("{}: ok\n", good.display())
    );
    let outcome = run(&[Path::new("-t"), &claims, &corrupt, &good])?;
    assert_eq!(outcome.status.code(), Some(1), "{outcome:?}");
    let stderr = String::from_utf8_lossy(&outcome.stderr);
    assert_eq!(
        stderr,
        format!(
            "mvdz: {}: corrupt: trailer SHA-256\nmvdz: {}: corrupt: demo checksum\n",
            claims.display(),
            corrupt.display()
        )
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn help_and_version_succeed() -> anyhow::Result<()> {
    let outcome = run(&[Path::new("--help")])?;
    assert_eq!(outcome.status.code(), Some(0), "{outcome:?}");
    assert!(String::from_utf8_lossy(&outcome.stdout).starts_with("usage: mvdz"));

    let outcome = run(&[Path::new("-V")])?;
    assert_eq!(outcome.status.code(), Some(0), "{outcome:?}");
    assert_eq!(
        String::from_utf8_lossy(&outcome.stdout),
        concat!("mvdz ", env!("CARGO_PKG_VERSION"), "\n")
    );

    let outcome = run(&[Path::new("--frobnicate")])?;
    assert_eq!(outcome.status.code(), Some(1), "{outcome:?}");
    assert!(outcome.stdout.is_empty());
    Ok(())
}

#[test]
fn list_prints_a_row_per_file() -> anyhow::Result<()> {
    let duel = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vectors/duel.normal.mvdz");
    let file_size = std::fs::metadata(&duel)?.len();
    let demo_size = demo("duel.normal.mvdz")?.len();

    let outcome = run(&[Path::new("-l"), &duel, Path::new("absent.mvdz")])?;
    assert_eq!(outcome.status.code(), Some(1), "{outcome:?}");
    let stdout = String::from_utf8_lossy(&outcome.stdout);
    let rows: Vec<Vec<&str>> = stdout
        .lines()
        .map(|line| line.split_whitespace().collect())
        .collect();
    assert_eq!(rows.len(), 2, "{stdout}");
    assert_eq!(
        rows[0],
        ["compressed", "uncompressed", "ratio", "duration", "name"]
    );
    assert_eq!(rows[1][..2], [file_size.to_string(), demo_size.to_string()]);
    assert!(String::from_utf8_lossy(&outcome.stderr).starts_with("mvdz: absent.mvdz: "));

    let outcome = run(&[Path::new("-l"), Path::new("--json"), &duel])?;
    assert!(outcome.status.success(), "{outcome:?}");
    assert!(
        String::from_utf8_lossy(&outcome.stdout)
            .starts_with(&format!("{{\"size_bytes\":{demo_size},"))
    );

    let outcome = run(&[Path::new("-l"), Path::new("absent.mvdz")])?;
    assert_eq!(outcome.status.code(), Some(1), "{outcome:?}");
    assert!(outcome.stdout.is_empty(), "no heading without a row");

    let outcome = run(&[Path::new("-l")])?;
    assert_eq!(outcome.status.code(), Some(1), "{outcome:?}");
    Ok(())
}

/// `/dev/null` holds nothing, so `--rm` must not delete the only copy.
#[cfg(unix)]
#[test]
fn rm_keeps_the_input_of_a_lost_output() -> anyhow::Result<()> {
    let dir = temp_dir("rm")?;
    let input = dir.join("duel.mvd");
    std::fs::write(&input, demo("duel.normal.mvdz")?)?;

    let outcome = run(&[
        Path::new("--rm"),
        Path::new("-fo"),
        Path::new("/dev/null"),
        &input,
    ])?;

    assert!(outcome.status.success(), "{outcome:?}");
    assert!(input.exists());
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[test]
fn stdin_goes_to_stdout() -> anyhow::Result<()> {
    let mut child = Command::new(BIN)
        .arg("-d")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = child.stdin.take().context("a piped stdin")?;
    let file = vector("duel.normal.mvdz")?;
    let writer = std::thread::spawn(move || std::io::Write::write_all(&mut stdin, &file));

    let outcome = child.wait_with_output()?;

    writer.join().ok().context("the writer thread")??;
    assert!(outcome.status.success(), "{outcome:?}");
    assert_eq!(outcome.stdout, demo("duel.normal.mvdz")?);
    Ok(())
}
