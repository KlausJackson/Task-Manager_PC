//! Records meetings, and writes down what is said in audio and video files.
//!
//! The writing is done by the program of whisper.cpp, which runs once for each file and ends. There is no
//! server, nothing stays in memory, and nothing leaves this computer.

use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::Relaxed};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use windows::core::HSTRING;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED};

/// What whisper wants: one channel with so many numbers a second.
const RATE: u32 = 16_000;
const HEADER: u32 = 44;
const NO_WINDOW: u32 = 0x0800_0000;
/// Everything else on the computer goes first.
const LOW_PRIORITY: u32 = 0x0000_4000;
const MODEL: &str = "Choose the whisper program and its model on the Assistant page, under \"AI model\".";

/// Endings that Windows can usually read.
pub const FILES: [&str; 20] = ["mp3", "wav", "m4a", "aac", "wma", "flac", "ogg", "opus", "webm", "mp4", "m4v", "mov", "mkv", "avi", "wmv", "3gp", "mpg", "mpeg", "ts", "amr"];

// ---------------------------------------------------------------- sound

struct Wav {
    file: BufWriter<File>,
    count: u32,
}

impl Wav {
    fn create(path: &Path) -> std::io::Result<Self> {
        let mut wav = Self { file: BufWriter::new(File::create(path)?), count: 0 };
        wav.header()?;
        Ok(wav)
    }

    fn header(&mut self) -> std::io::Result<()> {
        let size = self.count.saturating_mul(2);
        self.file.seek(SeekFrom::Start(0))?;
        for part in [&b"RIFF"[..], &(size.saturating_add(HEADER - 8)).to_le_bytes(), b"WAVEfmt ", &16_u32.to_le_bytes(), &[1, 0, 1, 0], &RATE.to_le_bytes(), &(RATE * 2).to_le_bytes(), &[2, 0, 16, 0], b"data", &size.to_le_bytes()] {
            self.file.write_all(part)?;
        }
        self.file.flush()
    }

    fn add(&mut self, sample: i16) -> std::io::Result<()> {
        self.count += 1;
        self.file.write_all(&sample.to_le_bytes())
    }

    /// The file can be read from now on, even if the computer is switched off.
    fn settle(&mut self) -> std::io::Result<()> {
        self.header()?;
        self.file.seek(SeekFrom::End(0)).map(drop)
    }
}

/// Seconds of a file that was recorded here, or `None` if it is another kind of file.
pub fn length(path: &Path) -> Option<u32> {
    let mut start = [0; HEADER as usize];
    let mut file = File::open(path).ok()?;
    file.read_exact(&mut start).ok()?;
    let is_own = start[..4] == *b"RIFF" && start[8..16] == *b"WAVEfmt " && start[20..24] == [1, 0, 1, 0] && start[24..28] == RATE.to_le_bytes() && start[34..40] == *b"\x10\0data";
    // The size of the file counts, because the header may be older.
    is_own.then(|| (file.metadata().map_or(0, |data| data.len()).saturating_sub(u64::from(HEADER)) / u64::from(RATE * 2)) as u32)
}

/// Makes one channel of all and changes the rate. What falls together is averaged.
struct Resampler {
    rate: u32,
    channels: usize,
    phase: u32,
    sum: i64,
    count: i64,
    last: i16,
}

impl Resampler {
    fn new(rate: u32, channels: u32) -> Self {
        Self { rate: rate.max(1), channels: channels.max(1) as usize, phase: 0, sum: 0, count: 0, last: 0 }
    }

    fn add(&mut self, bytes: &[u8], mut found: impl FnMut(i16) -> std::io::Result<()>) -> std::io::Result<()> {
        for frame in bytes.chunks_exact(self.channels * 2) {
            let all: i64 = frame.chunks_exact(2).map(|pair| i64::from(i16::from_le_bytes([pair[0], pair[1]]))).sum();
            self.sum += all / self.channels as i64;
            self.count += 1;
            self.phase += RATE;
            while self.phase >= self.rate {
                self.phase -= self.rate;
                if self.count > 0 {
                    self.last = (self.sum / self.count) as i16;
                    (self.sum, self.count) = (0, 0);
                }
                found(self.last)?;
            }
        }
        Ok(())
    }
}

/// COM for this thread, as long as it is needed.
struct Com;

impl Com {
    fn new() -> Self {
        // SAFETY: the call belongs together with the one in `drop`, on the same thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Com
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// The sound of an audio or video file, the way whisper wants it.
fn decode(source: &Path, target: &Path) -> Result<(), String> {
    let _com = Com::new();
    let result = with_windows(source, target);
    match result {
        Ok(()) => Ok(()),
        // Some kinds of files are only known to ffmpeg, if it is installed.
        Err(error) => with_ffmpeg(source, target).map_err(|_| error),
    }
}

fn with_windows(source: &Path, target: &Path) -> Result<(), String> {
    let wrong = |error: windows::core::Error| format!("Windows cannot read the sound of this file: {}", error.message());
    let disk = |error: std::io::Error| error.to_string();
    // SAFETY: the interfaces are used on this thread only, and a buffer is only read while it is locked.
    unsafe {
        MFStartup(MF_VERSION, MFSTARTUP_LITE).map_err(wrong)?;
        let result = (|| {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(source), None).map_err(wrong)?;
            let sound = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false).map_err(wrong)?;
            reader.SetStreamSelection(sound, true).map_err(|_| "There is no sound in this file.".to_owned())?;
            let kind = MFCreateMediaType().map_err(wrong)?;
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).map_err(wrong)?;
            kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM).map_err(wrong)?;
            kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16).map_err(wrong)?;
            reader.SetCurrentMediaType(sound, None, &kind).map_err(wrong)?;
            let format = || -> windows::core::Result<Resampler> {
                let kind = reader.GetCurrentMediaType(sound)?;
                Ok(Resampler::new(kind.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?, kind.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?))
            };
            let mut change = format().map_err(wrong)?;
            let mut wav = Wav::create(target).map_err(disk)?;
            loop {
                if IS_CANCELLED.load(Relaxed) {
                    return Err(CANCELLED.into());
                }
                let (mut flags, mut sample) = (0, None);
                reader.ReadSample(sound, 0, None, Some(&mut flags), None, Some(&mut sample)).map_err(wrong)?;
                if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
                    change = format().map_err(wrong)?;
                }
                if let Some(sample) = sample {
                    let buffer = sample.ConvertToContiguousBuffer().map_err(wrong)?;
                    let (mut data, mut size) = (std::ptr::null_mut(), 0);
                    buffer.Lock(&mut data, None, Some(&mut size)).map_err(wrong)?;
                    let written = change.add(std::slice::from_raw_parts(data, size as usize), |sample| wav.add(sample));
                    let _ = buffer.Unlock();
                    written.map_err(disk)?;
                }
                if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0 {
                    break;
                }
            }
            if wav.count == 0 {
                return Err("There is no sound in this file.".into());
            }
            wav.settle().map_err(disk)
        })();
        let _ = MFShutdown();
        result
    }
}

fn with_ffmpeg(source: &Path, target: &Path) -> Result<(), String> {
    if IS_CANCELLED.load(Relaxed) {
        return Err(CANCELLED.into());
    }
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-y", "-i"]).arg(source).args(["-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", "-bitexact"]).arg(target);
    let mut child = command.creation_flags(NO_WINDOW | LOW_PRIORITY).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|e| e.to_string())?;
    crate::system::end_with_app(&child);
    let is_ok = child.wait().is_ok_and(|status| status.success());
    if is_ok && length(target).is_some_and(|length| length > 0) { Ok(()) } else { Err("ffmpeg cannot read this file either.".into()) }
}

// -------------------------------------------------------------- writing

/// The program and what it needs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Voice {
    pub program: PathBuf,
    pub model: PathBuf,
    /// Two letters, or empty to find out.
    pub language: String,
}

impl Voice {
    pub fn new(settings: &std::collections::HashMap<String, String>) -> Self {
        let get = |name: &str| settings.get(name).map(PathBuf::from).unwrap_or_default();
        let program = Some(get("voiceProgram")).filter(|path| path.is_file()).or_else(program).unwrap_or_default();
        let model = Some(get("voiceModel")).filter(|path| path.is_file()).or_else(|| model(program.parent()?)).unwrap_or_default();
        Self { program, model, language: settings.get("voiceLanguage").cloned().unwrap_or_default() }
    }

    pub fn is_ready(&self) -> bool {
        self.program.is_file() && self.model.is_file()
    }

    /// Everything that is said in a file. Several files wait for each other.
    pub fn transcribe(&self, source: &Path) -> Result<String, String> {
        if !self.is_ready() {
            return Err(MODEL.into());
        }
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|broken| broken.into_inner());
        IS_CANCELLED.store(false, Relaxed);
        PROGRESS.store(0, Relaxed);
        let folder = std::env::temp_dir().join(format!("task-manager-{}", uuid::Uuid::new_v4()));
        let result = std::fs::create_dir_all(&folder).map_err(|e| e.to_string()).and_then(|()| {
            let (from, name) = if length(source).is_some() {
                (source.parent().unwrap_or(Path::new(".")).to_owned(), source.file_name().unwrap_or_default().to_string_lossy().into_owned())
            } else {
                decode(source, &folder.join("sound.wav"))?;
                (folder.clone(), "sound.wav".to_owned())
            };
            self.listen(&from, &name)
        });
        let _ = std::fs::remove_dir_all(folder);
        PROGRESS.store(NOTHING, Relaxed);
        result
    }

    fn listen(&self, folder: &Path, name: &str) -> Result<String, String> {
        let threads = std::thread::available_parallelism().map_or(2, |count| count.get() / 2).clamp(1, 6);
        let language = if self.language.is_empty() { "auto" } else { &self.language };
        let mut command = Command::new(&self.program);
        // Without the text before it, a silence is less likely to be filled with repetitions.
        command.arg("-m").arg(&self.model).args(["-l", language, "-t", &threads.to_string(), "-mc", "0", "-pp", "-f", name]);
        let mut child = command.current_dir(folder).creation_flags(NO_WINDOW | LOW_PRIORITY).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("The whisper program did not start: {e}"))?;
        crate::system::end_with_app(&child);
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        let output = std::thread::spawn(move || {
            let mut all = Vec::new();
            let _ = stdout.map(|mut from| from.read_to_end(&mut all));
            String::from_utf8_lossy(&all).into_owned()
        });
        let errors = std::thread::spawn(move || {
            let mut last = String::new();
            for line in stderr.map(BufReader::new).into_iter().flat_map(|from| from.split(b'\n')).map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line).trim().to_owned();
                if let Some(part) = line.split_once("progress =").and_then(|(_, rest)| rest.trim().trim_end_matches('%').parse().ok()) {
                    PROGRESS.store(part, Relaxed);
                } else if line.to_lowercase().contains("error") || line.contains("failed") {
                    last = line;
                }
            }
            last
        });
        let status = loop {
            if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                break status;
            }
            if IS_CANCELLED.load(Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CANCELLED.into());
            }
            std::thread::sleep(Duration::from_millis(150));
        };
        let (output, error) = (output.join().unwrap_or_default(), errors.join().unwrap_or_default());
        let text = paragraphs(&output);
        match text.is_empty() {
            false => Ok(text),
            true if status.success() => Err("Nothing was said in it.".into()),
            true => Err(format!("The whisper program could not read it. {error}")),
        }
    }
}

const CANCELLED: &str = "Stopped.";
const NOTHING: i32 = -1;
static IS_CANCELLED: AtomicBool = AtomicBool::new(false);
static PROGRESS: AtomicI32 = AtomicI32::new(NOTHING);

/// How many percent of a file are written down, while there is one.
pub fn progress() -> Option<i32> {
    Some(PROGRESS.load(Relaxed)).filter(|part| *part != NOTHING)
}

pub fn cancel() {
    IS_CANCELLED.store(true, Relaxed);
}

/// Next to the app or wherever Windows finds programs.
fn program() -> Option<PathBuf> {
    let own = std::env::current_exe().ok()?.parent()?.join("voice");
    let folders = std::env::var_os("PATH").unwrap_or_default();
    std::iter::once(own).chain(std::env::split_paths(&folders)).map(|folder| folder.join("whisper-cli.exe")).find(|path| path.is_file())
}

/// The largest one next to the program, which usually understands the most.
pub fn model(folder: &Path) -> Option<PathBuf> {
    let files = [folder.to_owned(), folder.join("models")].into_iter().filter_map(|folder| std::fs::read_dir(folder).ok()).flatten().flatten();
    let is_model = |name: &str| name.starts_with("ggml-") && name.ends_with(".bin") && !name.contains("silero");
    files.filter(|file| is_model(&file.file_name().to_string_lossy())).max_by_key(|file| file.metadata().map_or(0, |data| data.len())).map(|file| file.path())
}

/// Lines like "[00:01:02.000 --> 00:01:05.000]  Text" as paragraphs of about a minute. Long ones say when it was.
fn paragraphs(output: &str) -> String {
    let mut parts: Vec<(u32, String)> = Vec::new();
    let mut last = String::new();
    let mut end = 0;
    for line in output.lines() {
        let Some((time, text)) = line.trim().strip_prefix('[').and_then(|rest| rest.split_once(']')) else { continue };
        let seconds = |time: &str| time.trim().split('.').next().unwrap_or_default().split(':').fold(0, |all, part| all * 60 + part.parse::<u32>().unwrap_or(0));
        let Some((from, to)) = time.split_once("-->") else { continue };
        let text = text.trim();
        // Sounds are written like [Music] or (coughs). In silence the same sentence comes again and again.
        let is_sound = text.starts_with(['[', '(', '*', '♪']) && text.ends_with([']', ')', '*', '♪']);
        if text.is_empty() || is_sound || text == last {
            continue;
        }
        last = text.to_owned();
        end = seconds(to);
        match parts.last_mut().filter(|(start, _)| seconds(from) < start + 60) {
            Some((_, all)) => *all += &format!(" {text}"),
            None => parts.push((seconds(from), text.to_owned())),
        }
    }
    let is_long = end >= 120;
    parts.iter().map(|(start, text)| if is_long { format!("[{}] {text}", clock(*start)) } else { text.clone() }).collect::<Vec<_>>().join("\n")
}

/// Like 3:07 or 1:02:03.
pub fn clock(seconds: u32) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

// ------------------------------------------------------------ recording

static RECORDER: Mutex<Option<Recorder>> = Mutex::new(None);
/// How loud the microphone and the computer were a moment ago.
static LEVELS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

struct Recorder {
    path: PathBuf,
    since: Instant,
    stop: mpsc::Sender<()>,
    thread: std::thread::JoinHandle<()>,
}

/// Records the microphone and what the computer plays, until `stop` is called.
pub fn record(path: PathBuf) -> Result<(), String> {
    let mut recorder = RECORDER.lock().unwrap_or_else(|broken| broken.into_inner());
    if recorder.is_some() {
        return Err("A recording is running already.".into());
    }
    let (stop, stopped) = mpsc::channel();
    let (tell, told) = mpsc::channel();
    let target = path.clone();
    let thread = std::thread::Builder::new().name("recorder".into()).stack_size(256 * 1024).spawn(move || {
        let _com = Com::new();
        let sources = [Source::open(false), Source::open(true)];
        if sources.iter().all(Option::is_none) {
            return drop(tell.send(Err("Windows gave neither the microphone nor the sound of the computer.".to_owned())));
        }
        match Wav::create(&target) {
            Ok(wav) => {
                let _ = tell.send(Ok(()));
                let _ = capture(sources, wav, &stopped);
            }
            Err(error) => drop(tell.send(Err(error.to_string()))),
        }
    });
    let thread = thread.map_err(|e| e.to_string())?;
    told.recv().map_err(|_| "The recording did not start.")??;
    *recorder = Some(Recorder { path, since: Instant::now(), stop, thread });
    Ok(())
}

/// How many seconds the recording runs, and how loud the microphone and the computer are, from 0 to 1.
pub fn recording() -> Option<(u32, [f32; 2])> {
    let recorder = RECORDER.lock().unwrap_or_else(|broken| broken.into_inner());
    recorder.as_ref().map(|recorder| (recorder.since.elapsed().as_secs() as u32, [0, 1].map(|index: usize| LEVELS[index].load(Relaxed) as f32 / 32768.0)))
}

/// Ends the recording. Returns its file.
pub fn stop() -> Option<PathBuf> {
    let recorder = RECORDER.lock().unwrap_or_else(|broken| broken.into_inner()).take()?;
    let _ = recorder.stop.send(());
    let _ = recorder.thread.join();
    Some(recorder.path)
}

/// The microphone, or what the computer plays.
struct Source {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    /// Where the next sound belongs if nothing is missing.
    next: Option<i64>,
}

impl Source {
    fn open(is_computer: bool) -> Option<Self> {
        // SAFETY: the format lives until the call returns, and everything stays on this thread.
        unsafe {
            let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let device = devices.GetDefaultAudioEndpoint(if is_computer { eRender } else { eCapture }, eConsole).ok()?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
            let format = WAVEFORMATEX { wFormatTag: 1, nChannels: 1, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * 2, nBlockAlign: 2, wBitsPerSample: 16, cbSize: 0 };
            // Windows mixes the channels and changes the rate.
            let flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY | if is_computer { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 20_000_000, 0, &format, None).ok()?;
            let capture = client.GetService().ok()?;
            client.Start().ok()?;
            Some(Self { client, capture, next: None })
        }
    }

    /// Adds what came to `line`, whose first number belongs to the time `first`. Returns how loud it was.
    fn take(&mut self, line: &mut Vec<i32>, first: i64, start: i64) -> windows::core::Result<u32> {
        let mut loudest = 0;
        // SAFETY: the data is only read between getting and giving back the buffer.
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut count, mut flags, mut time) = (std::ptr::null_mut(), 0, 0, 0);
                self.capture.GetBuffer(&mut data, &mut count, &mut flags, None, Some(&mut time))?;
                let is_timed = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 && time != 0;
                let at = if is_timed { (time as i64 - start) * i64::from(RATE) / 10_000_000 } else { self.next.unwrap_or_else(|| (now() - start) * i64::from(RATE) / 10_000_000) };
                // One packet follows the other. Only after a pause, or when the clocks are apart, the time counts.
                let at = self.next.filter(|next| (at - next).abs() < i64::from(RATE / 12)).unwrap_or(at);
                self.next = Some(at + i64::from(count));
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 == 0 && !data.is_null() {
                    let samples = std::slice::from_raw_parts(data.cast::<i16>(), count as usize);
                    let end = (at + i64::from(count) - first).max(0) as usize;
                    // Never more than half a minute, whatever the device says about the time.
                    if end <= RATE as usize * 30 {
                        if line.len() < end {
                            line.resize(end, 0);
                        }
                        for (index, sample) in samples.iter().enumerate() {
                            if let Some(place) = usize::try_from(at + index as i64 - first).ok().and_then(|index| line.get_mut(index)) {
                                *place += i32::from(*sample);
                            }
                            loudest = loudest.max(u32::from(sample.unsigned_abs()));
                        }
                    }
                }
                self.capture.ReleaseBuffer(count)?;
            }
        }
        Ok(loudest)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// The clock that sound cards count with, in units of 100 ns.
fn now() -> i64 {
    let (mut count, mut a_second) = (0, 1);
    // SAFETY: both only write one number.
    unsafe {
        QueryPerformanceCounter(&mut count);
        QueryPerformanceFrequency(&mut a_second);
    }
    (i128::from(count) * 10_000_000 / i128::from(a_second.max(1))) as i64
}

/// Wakes up four times a second, so it costs next to nothing.
fn capture(mut sources: [Option<Source>; 2], mut wav: Wav, stopped: &mpsc::Receiver<()>) -> std::io::Result<()> {
    /// Sound may arrive late, so the end stays open for a moment.
    const OPEN: i64 = RATE as i64;
    // SAFETY: only tells Windows not to sleep while this thread runs.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
    let start = now();
    let (mut line, mut first) = (Vec::<i32>::new(), 0_i64);
    let mut ticks = 0_u32;
    let mut result;
    loop {
        let is_last = !matches!(stopped.recv_timeout(Duration::from_millis(250)), Err(mpsc::RecvTimeoutError::Timeout));
        for (index, source) in sources.iter_mut().enumerate() {
            let level = match source {
                Some(open) => match open.take(&mut line, first, start) {
                    Ok(level) => level,
                    Err(_) => { *source = None; 0 } // unplugged, or another one is used now
                },
                None => {
                    if ticks % 8 == 7 {
                        *source = Source::open(index == 1);
                    }
                    0
                }
            };
            LEVELS[index].store(level, Relaxed);
        }
        let until = (now() - start) * i64::from(RATE) / 10_000_000 - if is_last { 0 } else { OPEN };
        let count = (until - first).max(0) as usize;
        if line.len() < count {
            line.resize(count, 0);
        }
        result = line.drain(..count).try_for_each(|sample| wav.add(sample.clamp(-32768, 32767) as i16));
        first += count as i64;
        ticks += 1;
        if ticks % 40 == 0 && result.is_ok() {
            result = wav.settle();
        }
        if is_last || result.is_err() {
            break;
        }
    }
    LEVELS.iter().for_each(|level| level.store(0, Relaxed));
    unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    result.and(wav.settle())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> PathBuf {
        let folder = std::env::temp_dir().join(format!("task-speech-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// Two seconds of a tone in stereo with 48000 numbers a second.
    fn tone(path: &Path) {
        let mut bytes = Vec::new();
        for index in 0..96_000 {
            let value = ((index as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 12_000.0) as i16;
            bytes.extend([value.to_le_bytes(), value.to_le_bytes()].concat());
        }
        let size = bytes.len() as u32;
        let head = [&b"RIFF"[..], &(size + 36).to_le_bytes(), b"WAVEfmt ", &16_u32.to_le_bytes(), &[1, 0, 2, 0], &48_000_u32.to_le_bytes(), &192_000_u32.to_le_bytes(), &[4, 0, 16, 0], b"data", &size.to_le_bytes()].concat();
        std::fs::write(path, [head, bytes].concat()).unwrap();
    }

    #[test]
    fn sound_gets_the_right_shape() {
        let folder = folder();
        let (source, target) = (folder.join("tone é.wav"), folder.join("b.wav"));
        tone(&source);
        assert_eq!(length(&source), None);
        decode(&source, &target).unwrap();
        assert_eq!(length(&target), Some(2));
        let data = std::fs::read(&target).unwrap();
        let samples: Vec<i16> = data[44..].chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
        assert!((31_900..=32_100).contains(&samples.len()), "{}", samples.len());
        assert!(samples.iter().any(|sample| *sample > 11_000));
        let crossings = samples.windows(2).filter(|pair| pair[0] < 0 && pair[1] >= 0).count();
        assert!((875..=885).contains(&crossings), "it still has the same pitch: {crossings}");
        std::fs::write(folder.join("text.mp3"), "not a sound").unwrap();
        assert!(decode(&folder.join("text.mp3"), &target).is_err());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn output_becomes_paragraphs() {
        let output = "\n[00:00:00.000 --> 00:00:04.000]   Hello.\n[00:00:04.000 --> 00:00:09.000]   How are you?\n[00:00:09.000 --> 00:00:12.000]   How are you?\n[00:00:12.000 --> 00:00:20.000]   [BLANK_AUDIO]\n";
        assert_eq!(paragraphs(output), "Hello. How are you?");
        let long = format!("{output}[01:01:05.000 --> 01:01:09.000]  Later.");
        assert_eq!(paragraphs(&long), "[0:00] Hello. How are you?\n[1:01:05] Later.");
        assert_eq!(paragraphs(""), "");
    }

    /// Needs the program and a file: `TASK_MANAGER_VOICE` is the folder of whisper, `TASK_MANAGER_SOUND` what to read.
    #[test]
    #[ignore]
    fn writes_down_what_is_said() {
        let folder = PathBuf::from(std::env::var_os("TASK_MANAGER_VOICE").unwrap());
        let voice = Voice { program: folder.join("whisper-cli.exe"), model: model(&folder).unwrap(), language: String::new() };
        for file in std::env::var("TASK_MANAGER_SOUND").unwrap().split(';') {
            let start = Instant::now();
            println!("{file}: {:?} in {:?}", voice.transcribe(Path::new(file)), start.elapsed());
        }
        assert_eq!(progress(), None);
        assert!(Voice::default().transcribe(Path::new("x.wav")).is_err());
    }

    /// Records for real, so only when asked: `cargo test records -- --ignored`.
    #[test]
    #[ignore]
    fn records_what_is_played() {
        let folder = std::env::var_os("TASK_MANAGER_RECORD").map_or_else(folder, PathBuf::from);
        let path = folder.join("meeting.wav");
        record(path.clone()).unwrap();
        assert!(record(folder.join("other.wav")).is_err());
        for _ in 0..7 {
            std::thread::sleep(Duration::from_secs(1));
            println!("{:?}", recording());
        }
        assert_eq!(stop(), Some(path.clone()));
        assert!(recording().is_none() && stop().is_none());
        assert!((6..=8).contains(&length(&path).unwrap()));
        if std::env::var_os("TASK_MANAGER_RECORD").is_none() {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}
