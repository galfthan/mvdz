use std::io::{IsTerminal, Read, Write};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const STDIO: &str = "-";
const FILE_SUFFIX: &str = ".mvdz";
const DEMO_SUFFIX: &str = ".mvd";

fn main() -> ExitCode {
    const USAGE: &str = "\
usage: mvdz [options] [file...]

Compresses each file to file.mvdz (game.mvd to game.mvdz) and keeps the input.
With no file, or with -, reads standard input and writes standard output.

  -d, --decompress   game.mvdz to game.mvd
  -t, --test         decode without output, check the duration and SHA-256 too
  -l, --list         sizes, ratio and duration, without decoding
      --json         with -l: size, duration, CRC-32 and SHA-256, one object a line
  -c, --stdout       write to standard output
  -o, --output FILE  write to FILE
  -f, --force        overwrite an existing file, write compressed data to a terminal
  -k, --keep         keep the input (the default)
      --rm           delete the input once its output is written
  -T, --threads N    threads, 0 for one per core (the default)
  -q, --quiet        print errors only (the default)
  -v, --verbose      print a line per file
  -h, --help
  -V, --version
";

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse(&arguments) {
        Ok(Command::Run(args)) => args,
        Ok(Command::Help) => return print(USAGE),
        Ok(Command::Version) => return print(concat!("mvdz ", env!("CARGO_PKG_VERSION"), "\n")),
        Err(message) => {
            eprintln!("mvdz: {message}\nTry `mvdz --help`.");
            return ExitCode::FAILURE;
        }
    };

    let is_ok = match args.mode {
        Mode::Compress | Mode::Decompress => convert(&args),
        Mode::List => list(&args),
        Mode::Test => test(&args),
    };
    if is_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn print(text: &str) -> ExitCode {
    let _ = std::io::stdout().write_all(text.as_bytes());
    ExitCode::SUCCESS
}

enum Command {
    Help,
    Run(Args),
    Version,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Compress,
    Decompress,
    List,
    Test,
}

#[derive(Debug, PartialEq, Eq)]
enum Destination {
    BesideInput,
    File(String),
    Stdout,
}

#[derive(Debug)]
struct Args {
    mode: Mode,
    destination: Destination,
    files: Vec<String>,
    max_threads: u8,
    inputs: Inputs,
    report: Report,
    should_overwrite: bool,
    is_json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Inputs {
    Keep,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Report {
    EachFile,
    Errors,
}

/// As gzip and zstd: short flags combine (`-dc`), a value is attached or next (`-T4`, `-T 4`).
fn parse(arguments: &[String]) -> Result<Command, String> {
    let mut args = Args {
        mode: Mode::Compress,
        destination: Destination::BesideInput,
        files: Vec::new(),
        max_threads: 0,
        inputs: Inputs::Keep,
        report: Report::Errors,
        should_overwrite: false,
        is_json: false,
    };
    let mut rest = arguments.iter();

    while let Some(argument) = rest.next() {
        if argument == "--" {
            args.files.extend(rest.by_ref().cloned());
            break;
        }

        let flags: Vec<(char, &str)> = if let Some(long) = argument.strip_prefix("--") {
            let (name, value) = long.split_once('=').unwrap_or((long, ""));
            vec![(short_flag(name)?, value)]
        } else if let Some(cluster) = argument.strip_prefix('-').filter(|flags| !flags.is_empty()) {
            cluster
                .char_indices()
                .map(|(position, flag)| (flag, &cluster[position + flag.len_utf8()..]))
                .collect()
        } else {
            args.files.push(argument.clone());
            continue;
        };

        for (flag, attached) in flags {
            let mut value = || match attached {
                "" => rest
                    .next()
                    .cloned()
                    .ok_or_else(|| format!("-{flag} needs a value")),
                attached => Ok(attached.to_owned()),
            };
            match flag {
                'd' => args.mode = Mode::Decompress,
                't' => args.mode = Mode::Test,
                'l' => args.mode = Mode::List,
                'j' => args.is_json = true,
                'c' => args.destination = Destination::Stdout,
                'f' => args.should_overwrite = true,
                'k' => args.inputs = Inputs::Keep,
                'r' => args.inputs = Inputs::Remove,
                'q' => args.report = Report::Errors,
                'v' => args.report = Report::EachFile,
                'h' => return Ok(Command::Help),
                'V' => return Ok(Command::Version),
                'o' => {
                    args.destination = Destination::File(value()?);
                    break;
                }
                'T' => {
                    let threads = value()?;
                    args.max_threads = threads
                        .parse()
                        .map_err(|_| format!("{threads} is not a thread count"))?;
                    break;
                }
                _ => return Err(format!("unknown option -{flag}")),
            }
        }
    }

    check(&mut args)?;
    Ok(Command::Run(args))
}

/// The letter `parse` knows a long option by; `--json` and `--rm` have no short form.
fn short_flag(name: &str) -> Result<char, String> {
    match name {
        "decompress" | "uncompress" => Ok('d'),
        "test" => Ok('t'),
        "list" => Ok('l'),
        "json" => Ok('j'),
        "stdout" => Ok('c'),
        "output" => Ok('o'),
        "force" => Ok('f'),
        "keep" => Ok('k'),
        "rm" => Ok('r'),
        "threads" => Ok('T'),
        "quiet" => Ok('q'),
        "verbose" => Ok('v'),
        "help" => Ok('h'),
        "version" => Ok('V'),
        _ => Err(format!("unknown option --{name}")),
    }
}

fn check(args: &mut Args) -> Result<(), String> {
    let has_stdio = args.files.iter().any(|file| file == STDIO);
    if args.mode == Mode::List && (args.files.is_empty() || has_stdio) {
        return Err("--list needs files".into());
    }
    if args.files.is_empty() {
        args.files.push(STDIO.into());
    }

    let has_several = args.files.len() > 1;
    if has_several && has_stdio {
        return Err("- cannot be one of several files".into());
    }
    // one demo a file: several outputs cannot share one
    if has_several && args.destination != Destination::BesideInput {
        return Err("-c and -o take one file".into());
    }
    Ok(())
}

fn convert(args: &Args) -> bool {
    let jobs = jobs(args);
    let (workers, max_threads) = if jobs.len() > 1 {
        (thread_count(args.max_threads), 1)
    } else {
        (1, args.max_threads)
    };
    let next = AtomicUsize::new(0);
    let has_failed = AtomicBool::new(false);

    let work = || {
        while let Some((input, output)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
            if let Err(error) = convert_one(args, input, output, max_threads) {
                eprintln!("mvdz: {input}: {error}");
                has_failed.store(true, Ordering::Relaxed);
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..workers {
            scope.spawn(work);
        }
        work();
    });
    !has_failed.load(Ordering::Relaxed)
}

/// An input and its output name, or why it has none.
type Job = (String, Result<String, String>);

fn jobs(args: &Args) -> Vec<Job> {
    let mut seen = std::collections::HashMap::new();
    args.files
        .iter()
        .map(|input| {
            let output = output_of(args, input).and_then(|output| {
                match seen.insert(output.clone(), input.clone()) {
                    Some(previous) => Err(format!("{output} is also the output of {previous}")),
                    None => Ok(output),
                }
            });
            (input.clone(), output)
        })
        .collect()
}

fn output_of(args: &Args, input: &str) -> Result<String, String> {
    match &args.destination {
        Destination::File(path) => Ok(path.clone()),
        Destination::Stdout => Ok(STDIO.into()),
        Destination::BesideInput if input == STDIO => Ok(STDIO.into()),
        Destination::BesideInput => output_name(input, args.mode),
    }
}

fn output_name(input: &str, mode: Mode) -> Result<String, String> {
    let is_file = has_suffix_ignoring_case(input, FILE_SUFFIX);
    if mode == Mode::Decompress {
        if !is_file {
            return Err("not named *.mvdz (-o names the output)".into());
        }
        let stem = &input[..input.len() - FILE_SUFFIX.len()];
        return Ok(format!("{stem}{DEMO_SUFFIX}"));
    }

    if is_file {
        return Err("already .mvdz".into());
    }
    let stem = if has_suffix_ignoring_case(input, DEMO_SUFFIX) {
        &input[..input.len() - DEMO_SUFFIX.len()]
    } else {
        input
    };
    Ok(format!("{stem}{FILE_SUFFIX}"))
}

fn convert_one(
    args: &Args,
    input: &str,
    output: &Result<String, String>,
    max_threads: u8,
) -> Result<(), String> {
    let output = output.as_ref().map_err(Clone::clone)?;
    let is_compress = args.mode == Mode::Compress;
    if !args.should_overwrite {
        if is_compress && output == STDIO && std::io::stdout().is_terminal() {
            return Err("compressed data not written to a terminal (-f forces)".into());
        }
        if !is_compress && input == STDIO && std::io::stdin().is_terminal() {
            return Err("compressed data not read from a terminal (-f forces)".into());
        }
    }

    let is_existing_file = is_regular_file(output);
    if is_existing_file && !args.should_overwrite {
        return Err(format!("{output} exists (-f overwrites)"));
    }
    let is_same_file =
        is_existing_file && std::fs::canonicalize(input).ok() == std::fs::canonicalize(output).ok();
    if is_same_file {
        return Err(format!("{output} is the input"));
    }

    if is_compress {
        compress_one(input, output, max_threads)
    } else {
        decompress_one(input, output, max_threads)
    }?;
    if args.report == Report::EachFile {
        eprintln!("{input}: {}", summary(input, output, is_compress));
    }

    // an output that is no file, such as /dev/null, holds nothing: keep the input
    if args.inputs == Inputs::Remove && input != STDIO && is_regular_file(output) {
        std::fs::remove_file(input).map_err(|error| format!("--rm: {error}"))?;
    }
    Ok(())
}

fn is_regular_file(path: &str) -> bool {
    path != STDIO && std::fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

/// `ratio 0.221, game.mvdz`, or the output alone when a size is unknown.
fn summary(input: &str, output: &str, is_compress: bool) -> String {
    let size = |path: &str| std::fs::metadata(path).map(|metadata| metadata.len());
    let (Ok(input_size), Ok(output_size)) = (size(input), size(output)) else {
        return output.to_owned();
    };
    let (file_size, demo_size) = if is_compress {
        (output_size, input_size)
    } else {
        (input_size, output_size)
    };
    format!("ratio {}, {output}", ratio(file_size, demo_size))
}

#[allow(clippy::cast_precision_loss)]
fn ratio(file_size: u64, demo_size: u64) -> String {
    if demo_size == 0 {
        return "-".into();
    }
    format!("{:.3}", file_size as f64 / demo_size as f64)
}

fn compress_one(input: &str, output: &str, max_threads: u8) -> Result<(), String> {
    let encoder = mvdz::Encoder::new().max_threads(max_threads);
    let reader = open_input(input)?;
    try_write_with(output, |writer| {
        encoder.encode(reader, writer)?;
        Ok(())
    })
}

fn decompress_one(input: &str, output: &str, max_threads: u8) -> Result<(), String> {
    // segment by segment: neither the file nor the demo is held whole
    let reader = open_input(input)?;
    try_write_with(output, |writer| {
        let mut decoder = mvdz::Decoder::new(reader)?.max_threads(max_threads);
        std::io::copy(&mut decoder, writer)?;
        writer.flush()
    })
}

fn open_input(path: &str) -> Result<Box<dyn Read>, String> {
    if path == STDIO {
        Ok(Box::new(std::io::stdin().lock()))
    } else {
        let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
        Ok(Box::new(std::io::BufReader::new(file)))
    }
}

/// A regular file gets its name once `write_output` succeeds: no existing file is truncated.
fn try_write_with(
    path: &str,
    write_output: impl FnOnce(&mut dyn Write) -> std::io::Result<()>,
) -> Result<(), String> {
    if path == "-" {
        return match write_output(&mut std::io::stdout().lock()) {
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
            result => result.map_err(|error| error.to_string()),
        };
    }
    let path = std::path::Path::new(path);
    let is_special = std::fs::metadata(path).is_ok_and(|metadata| !metadata.is_file());
    if is_special {
        let mut device = std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|error| error.to_string())?;
        return write_output(&mut device).map_err(|error| error.to_string());
    }
    let unfinished = path.with_added_extension(format!("{}.tmp", std::process::id()));
    let mut file = std::fs::File::create_new(&unfinished).map_err(|error| error.to_string())?;
    write_output(&mut file)
        .and_then(|()| std::fs::rename(&unfinished, path))
        .map_err(|error| {
            let _ = std::fs::remove_file(&unfinished);
            error.to_string()
        })
}

fn has_suffix_ignoring_case(name: &str, suffix: &str) -> bool {
    name.len() >= suffix.len()
        && name.as_bytes()[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

/// Counts as the library does.
fn thread_count(max_threads: u8) -> usize {
    let available = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    match max_threads {
        0 => available,
        max_threads => usize::from(max_threads).min(available),
    }
}

fn test(args: &Args) -> bool {
    let mut is_ok = true;
    for path in &args.files {
        let result = open_input(path).and_then(|input| {
            mvdz::verify(input, args.max_threads).map_err(|error| error.to_string())
        });
        match result {
            Ok(()) if args.report == Report::EachFile => eprintln!("{path}: ok"),
            Ok(()) => {}
            Err(error) => {
                eprintln!("mvdz: {path}: {error}");
                is_ok = false;
            }
        }
    }
    is_ok
}

fn list(args: &Args) -> bool {
    let mut stdout = std::io::stdout().lock();
    let mut is_ok = true;
    let mut rows = Vec::new();

    for path in &args.files {
        match list_line(path, args.is_json) {
            Ok(row) => rows.push(row),
            Err(error) => {
                eprintln!("mvdz: {path}: {error}");
                is_ok = false;
            }
        }
    }

    let has_heading = !args.is_json && !rows.is_empty();
    let heading = has_heading.then(|| {
        format!(
            "{:>12} {:>12} {:>6} {:>9}  name",
            "compressed", "uncompressed", "ratio", "duration"
        )
    });
    for line in heading.into_iter().chain(rows) {
        // a reader that left, as `head` does, is no error
        if writeln!(stdout, "{line}").is_err() {
            break;
        }
    }
    is_ok
}

fn list_line(path: &str, is_json: bool) -> Result<String, String> {
    const SECS_PER_MIN: u64 = 60;

    let file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let file_size = file.metadata().map_err(|error| error.to_string())?.len();
    let info = mvdz::Info::read(file).map_err(|error| error.to_string())?;
    if is_json {
        return Ok(info_json(&info));
    }

    let secs = info.duration().as_secs();
    Ok(format!(
        "{file_size:>12} {:>12} {:>6} {:>6}:{:02}  {path}",
        info.size(),
        ratio(file_size, info.size()),
        secs / SECS_PER_MIN,
        secs % SECS_PER_MIN,
    ))
}

fn info_json(info: &mvdz::Info) -> String {
    use std::fmt::Write as _;
    // numbers and hexadecimal strings only: nothing needs escaping
    let mut json = format!(
        "{{\"size_bytes\":{},\"duration_ms\":{},\"crc32\":\"{:08x}\",\"sha256\":\"",
        info.size(),
        info.duration().as_millis(),
        info.crc32(),
    );
    for byte in info.sha256() {
        let _ = write!(json, "{byte:02x}");
    }
    json.push_str("\"}");
    json
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context as _;
    use pretty_assertions::assert_eq;

    fn parsed(arguments: &[&str]) -> anyhow::Result<Args> {
        let arguments: Vec<String> = arguments.iter().map(|&argument| argument.into()).collect();
        match parse(&arguments).map_err(anyhow::Error::msg)? {
            Command::Run(args) => Ok(args),
            Command::Help | Command::Version => anyhow::bail!("not a run"),
        }
    }

    #[test]
    fn flags_combine_and_take_values() -> anyhow::Result<()> {
        let args = parsed(&["-dfT4", "-oout.mvd", "in.mvdz"])?;
        assert_eq!(args.mode, Mode::Decompress);
        assert!(args.should_overwrite);
        assert_eq!(args.max_threads, 4);
        assert_eq!(args.destination, Destination::File("out.mvd".into()));
        assert_eq!(args.files, ["in.mvdz"]);

        let args = parsed(&["--threads=2", "--output", "out", "--rm", "-k", "--", "-in"])?;
        assert_eq!(args.max_threads, 2);
        assert_eq!(args.destination, Destination::File("out".into()));
        assert_eq!(args.inputs, Inputs::Keep);
        assert_eq!(args.files, ["-in"]);

        let args = parsed(&["-c"])?;
        assert_eq!(args.destination, Destination::Stdout);
        assert_eq!(args.files, [STDIO]);
        Ok(())
    }

    #[test]
    fn misuse_is_refused() {
        let cases: [&[&str]; 7] = [
            &["-x"],
            &["--unknown"],
            &["-T"],
            &["-T", "many"],
            &["-c", "a.mvd", "b.mvd"],
            &["-l"],
            &["a.mvd", "-"],
        ];
        for arguments in cases {
            assert!(parsed(arguments).is_err(), "{arguments:?}");
        }
    }

    #[test]
    fn outputs_are_named_after_inputs() {
        let cases = [
            ("game.mvd", Mode::Compress, Ok("game.mvdz")),
            ("game.MVD", Mode::Compress, Ok("game.mvdz")),
            ("game.qwd", Mode::Compress, Ok("game.qwd.mvdz")),
            ("game.mvdz", Mode::Compress, Err(())),
            ("game.mvdz", Mode::Decompress, Ok("game.mvd")),
            ("game.MVDZ", Mode::Decompress, Ok("game.mvd")),
            ("game.bin", Mode::Decompress, Err(())),
        ];
        for (input, mode, expected) in cases {
            let name = output_name(input, mode).map_err(|_| ());
            assert_eq!(name, expected.map(str::to_owned), "{input}");
        }
    }

    #[test]
    fn failed_output_keeps_the_old_file() -> anyhow::Result<()> {
        let dir = std::env::temp_dir().join(format!("mvdz-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("out");
        let name = path.to_str().context("a UTF-8 path")?;
        try_write_with(name, |writer| writer.write_all(b"one")).map_err(anyhow::Error::msg)?;
        assert_eq!(std::fs::read(&path)?, b"one");
        let failed = try_write_with(name, |_| Err(std::io::Error::other("fill")));
        assert!(failed.is_err());
        assert_eq!(std::fs::read(&path)?, b"one");
        assert_eq!(std::fs::read_dir(&dir)?.count(), 1);
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }

    #[test]
    fn info_json_describes_the_demo() -> anyhow::Result<()> {
        use std::fmt::Write as _;
        const DEM_ALL: u8 = 6;
        const SVC_NOP: u8 = 1;
        let payload = [SVC_NOP; 1000];
        let frame = [&[1, DEM_ALL][..], &1000u32.to_le_bytes(), &payload].concat();
        let demo = frame.repeat(1100);
        let mut file = Vec::new();
        mvdz::Encoder::new().encode(std::io::Cursor::new(&demo), &mut file)?;
        let info = mvdz::Info::read(std::io::Cursor::new(&file))?;
        let json: serde_json::Value = serde_json::from_str(&info_json(&info))?;
        let sha256 = info.sha256().iter().fold(String::new(), |mut hex, byte| {
            let _ = write!(hex, "{byte:02x}");
            hex
        });
        assert_eq!(json["size_bytes"], demo.len());
        assert_eq!(json["duration_ms"], 1100);
        assert_eq!(json["crc32"], format!("{:08x}", info.crc32()));
        assert_eq!(json["sha256"], sha256);
        Ok(())
    }
}
