//! Sound effects and music.  Sounds are named by labels in the UI\SoundInfo tables, which
//! give each label its files, volume, pitch, and 3D distances; music plays from
//! semicolon-separated playlists.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use rodio::{Decoder, Player, Source};

pub mod clip;
pub mod midi;
pub mod reverb;
use w3_formats::slk::Table;
use w3_mpq::Chain;

/// The sound tables, in the order labels are looked up.
const TABLES: &[&str] = &[
    "UI\\SoundInfo\\UISounds.slk",
    "UI\\SoundInfo\\UnitAckSounds.slk",
    "UI\\SoundInfo\\UnitCombatSounds.slk",
    "UI\\SoundInfo\\AnimSounds.slk",
    "UI\\SoundInfo\\AbilitySounds.slk",
    "UI\\SoundInfo\\AmbienceSounds.slk",
    "UI\\SoundInfo\\EnvironmentSounds.slk",
    "UI\\SoundInfo\\DialogSounds.slk",
    "UI\\SoundInfo\\MIDISounds.slk",
];

/// One label from the sound tables.
#[derive(Clone, Debug, Default)]
pub struct SoundDef {
    /// The label as its table writes it.
    pub name: String,
    pub files: Vec<String>,
    /// 0 to 127.
    pub volume: f32,
    pub pitch: f32,
    pub pitch_variance: f32,
    pub flags: Vec<String>,
    pub min_distance: f32,
    pub max_distance: f32,
    pub cutoff: f32,
    pub channel: i32,
    /// The label's EAX category (EAXFlags), for environmental effects.
    pub eax: String,
}

impl SoundDef {
    pub fn has_flag(&self, f: &str) -> bool {
        self.flags.iter().any(|x| x.eq_ignore_ascii_case(f))
    }
}

/// A sound file's samples, its channels made one, at `rate`; None if it does not decode or
/// is longer than a sound kept whole (`clip::LONGEST`).
pub fn decode_mono(data: Vec<u8>, rate: u32) -> Option<Vec<f32>> {
    clip::Clip::decode(Arc::from(data), 1, rate).map(|c| c.samples.to_vec())
}

fn parse_defs(t: &Table, out: &mut HashMap<String, SoundDef>) {
    let get = |row: &str, col: &str| t.get(row, col).map(|v| v.as_str()).unwrap_or_default();
    let num = |row: &str, col: &str, d: f32| get(row, col).trim().parse::<f32>().unwrap_or(d);
    for name in &t.order {
        let dir = get(name, "DirectoryBase");
        let files = get(name, "FileNames")
            .split(',')
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(|f| format!("{dir}{f}"))
            .collect();
        let def = SoundDef {
            name: name.clone(),
            files,
            volume: num(name, "Volume", 127.0),
            pitch: num(name, "Pitch", 1.0),
            pitch_variance: num(name, "PitchVariance", 0.0),
            flags: get(name, "Flags").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            min_distance: num(name, "MinDistance", 0.0),
            max_distance: num(name, "MaxDistance", 10000.0),
            cutoff: num(name, "DistanceCutoff", 0.0),
            channel: num(name, "Channel", 0.0) as i32,
            eax: get(name, "EAXFlags").trim().to_string(),
        };
        out.entry(name.to_ascii_lowercase()).or_insert(def);
    }
}

/// Where a voice sounds: in the sound effects' own mix (`clip::Mix`), or on a player
/// of its own (a MIDI piece, a sound too long to keep).
enum Out {
    Mixed(clip::Mix, u64),
    Player(Player),
}

/// A playing sound.
struct Voice {
    id: u64,
    out: Out,
    /// World position for 3D sounds.
    position: Option<[f32; 3]>,
    volume: f32,
    distances: (f32, f32, f32),
    /// A fade: start, length, and the levels it runs between; a fade to zero stops the
    /// voice at its end.
    fade: Option<(std::time::Instant, f32, f32, f32)>,
    /// The sound's channel (its SLK Channel), whose volume group scales it.
    channel: usize,
    /// A directional sound's cone: inside and outside half-angles (radians), the gain
    /// outside, and the way it points.
    cone: Option<(f32, f32, f32, [f32; 3])>,
}

impl Drop for Voice {
    fn drop(&mut self) {
        // A player stops as it is dropped; the mix is told.
        if let Out::Mixed(m, h) = &self.out {
            m.stop(*h);
        }
    }
}

impl Voice {
    fn set_volume(&self, volume: f32) {
        match &self.out {
            Out::Mixed(m, h) => m.set_gain(*h, volume),
            Out::Player(p) => p.set_volume(volume),
        }
    }

    fn done(&self) -> bool {
        match &self.out {
            Out::Mixed(m, h) => !m.playing(*h),
            Out::Player(p) => p.empty(),
        }
    }

    fn fade_level(&self) -> f32 {
        match self.fade {
            Some((start, secs, from, to)) => {
                let t = (start.elapsed().as_secs_f32() / secs.max(1e-3)).min(1.0);
                from + (to - from) * t
            }
            None => 1.0,
        }
    }
}

pub struct Audio {
    sink: Option<rodio::MixerDeviceSink>,
    chain: Arc<Chain>,
    defs: HashMap<String, SoundDef>,
    /// Model event codes (e.g. FBCL) to sound labels, from AnimLookups.slk.
    pub anim_lookups: HashMap<String, String>,
    files: HashMap<String, Option<Arc<[u8]>>>,
    /// The sound effects' mix, playing on the output.
    mix: Option<clip::Mix>,
    /// Sounds decoded at the output's rate and channels (`clip`), by file; None for a
    /// file that streams instead.  Emptied past `CLIPS_BUDGET` bytes (a voice holds its
    /// own clip's samples).
    clips: HashMap<String, Option<Arc<clip::Clip>>>,
    clip_bytes: usize,
    voices: Vec<Voice>,
    next_id: u64,
    listener: [f32; 3],
    music: Option<Player>,
    playlist: Vec<String>,
    playlist_pos: usize,
    /// The playlist a thematic piece interrupted, and where it was.
    before_thematic: Option<(Vec<String>, usize)>,
    /// The playlist StopMusic left, for ResumeMusic.
    stopped: Option<(Vec<String>, usize)>,
    /// The script's music volume (SetMusicVolume, 0 to 1), under the player's.
    script_music_volume: f32,
    pub sound_volume: f32,
    pub music_volume: f32,
    /// Each channel's volume group level (VolumeGroupSetVolume), music's channel 7.
    channel_gain: [f32; 16],
    rng: u64,
    /// MIDISounds.slk: label to (MIDI file, DLS file, volume 0 to 127).
    midi_defs: HashMap<String, (String, String, f32)>,
    banks: HashMap<String, Option<Arc<midi::Bank>>>,
    songs: HashMap<String, Option<Arc<midi::Song>>>,
    /// EAXDefs.slk: each EAX category's EAX2Room level, in millibels.
    eax_rooms: HashMap<String, f32>,
    /// EnvironmentSounds.slk's environments by name.
    environments: HashMap<String, reverb::Environment>,
    /// The sound environment (NewSoundEnvironment), when environmental effects are on.
    environment: Option<reverb::Environment>,
    environment_name: String,
    /// The Environmental Effects option.
    environmental_effects: bool,
}

impl Audio {
    #[cfg(target_os = "macos")]
    fn open_sink() -> Result<rodio::MixerDeviceSink, rodio::DeviceSinkError> {
        // CoreAudio keeps an explicitly requested buffer size for the lifetime of the
        // process. Let it choose the device's native size instead of rodio's fixed 50 ms size.
        rodio::DeviceSinkBuilder::from_default_device()
            .map(|builder| builder.with_buffer_size(cpal::BufferSize::Default))
            .and_then(rodio::DeviceSinkBuilder::open_stream)
            .or_else(|_| rodio::DeviceSinkBuilder::open_default_sink())
    }

    #[cfg(not(target_os = "macos"))]
    fn open_sink() -> Result<rodio::MixerDeviceSink, rodio::DeviceSinkError> {
        rodio::DeviceSinkBuilder::open_default_sink()
    }

    /// Opens the default output device; without one, every call does nothing.
    pub fn new(chain: Arc<Chain>) -> Audio {
        let sink = match Self::open_sink() {
            Ok(mut s) => {
                s.log_on_drop(false);
                Some(s)
            }
            Err(e) => {
                log::warn!("no audio output: {e}");
                None
            }
        };
        let mut defs = HashMap::new();
        for t in TABLES {
            if let Ok(s) = chain.read_string(t) {
                parse_defs(&Table::parse(&s), &mut defs);
            }
        }
        let mut midi_defs = HashMap::new();
        if let Ok(s) = chain.read_string("UI\\SoundInfo\\MIDISounds.slk") {
            let t = Table::parse(&s);
            let get = |row: &str, col: &str| t.get(row, col).map(|v| v.as_str()).unwrap_or_default();
            for k in &t.order {
                let dir = get(k, "DirectoryBase");
                let sep = if dir.ends_with('\\') { "" } else { "\\" };
                let volume = get(k, "Volume").trim().parse().unwrap_or(127.0);
                midi_defs.insert(k.to_ascii_lowercase(), (format!("{dir}{sep}{}", get(k, "MIDIFileName")), format!("{dir}{sep}{}", get(k, "DLSFileName")), volume));
            }
        }
        let mut eax_rooms = HashMap::new();
        if let Ok(s) = chain.read_string("UI\\SoundInfo\\EAXDefs.slk") {
            let t = Table::parse(&s);
            for k in &t.order {
                if let Some(v) = t.get(k, "EAX2Room").and_then(|v| v.as_str().trim().parse::<f32>().ok()) {
                    eax_rooms.insert(k.to_ascii_lowercase(), v);
                }
            }
        }
        let mut environments = HashMap::new();
        if let Ok(s) = chain.read_string("UI\\SoundInfo\\EnvironmentSounds.slk") {
            let t = Table::parse(&s);
            for k in &t.order {
                let num = |col: &str| t.get(k, col).and_then(|v| v.as_str().trim().parse::<f32>().ok()).unwrap_or(0.0);
                let env = reverb::Environment {
                    decay_time: num("DecayTime"),
                    decay_hf_ratio: num("DecayHFRatio"),
                    room: num("Room"),
                    reflections: num("Reflections"),
                    reverb: num("Reverb"),
                    reflections_delay: num("ReflectionsDelay"),
                    reverb_delay: num("ReverbDelay"),
                };
                environments.insert(k.to_ascii_lowercase(), env);
            }
        }
        let mut anim_lookups = HashMap::new();
        if let Ok(s) = chain.read_string("UI\\SoundInfo\\AnimLookups.slk") {
            let t = Table::parse(&s);
            for k in &t.order {
                if let Some(v) = t.get(k, "SoundLabel") {
                    anim_lookups.insert(k.to_ascii_uppercase(), v.as_str());
                }
            }
        }
        let mix = sink.as_ref().map(|s| {
            let (mix, src) = clip::Mix::new(s.config().channel_count().get(), s.config().sample_rate().get());
            s.mixer().add(src);
            mix
        });
        Audio {
            sink,
            chain,
            defs,
            anim_lookups,
            files: HashMap::new(),
            mix,
            clips: HashMap::new(),
            clip_bytes: 0,
            voices: Vec::new(),
            next_id: 1,
            listener: [0.0; 3],
            music: None,
            playlist: Vec::new(),
            playlist_pos: 0,
            before_thematic: None,
            stopped: None,
            script_music_volume: 1.0,
            channel_gain: [1.0; 16],
            sound_volume: 1.0,
            music_volume: 1.0,
            rng: 0x2545_f491_4f6c_dd1d,
            midi_defs,
            banks: HashMap::new(),
            songs: HashMap::new(),
            eax_rooms,
            environments,
            environment: None,
            environment_name: String::new(),
            environmental_effects: true,
        }
    }

    /// NewSoundEnvironment: the environment 3D sounds reverberate in from now on.
    pub fn set_environment(&mut self, name: &str) {
        self.environment_name = name.to_ascii_lowercase();
        let env = self.environments.get(&self.environment_name).copied();
        if env != self.environment {
            self.environment = env;
            self.update_room();
        }
    }

    /// The Environmental Effects option.
    pub fn set_environmental_effects(&mut self, on: bool) {
        if on != self.environmental_effects {
            self.environmental_effects = on;
            self.update_room();
        }
    }

    /// The mix's reverberation follows the environment and the option.
    fn update_room(&self) {
        if let Some(m) = self.mix.as_ref() {
            m.set_room(self.environment.filter(|_| self.environmental_effects));
        }
    }

    /// A file's sound decoded at the output's rate and channels (`clip::Clip`), once.
    fn clip(&mut self, path: &str) -> Option<Arc<clip::Clip>> {
        const CLIPS_BUDGET: usize = 192 << 20;
        let key = path.to_ascii_lowercase();
        if let Some(c) = self.clips.get(&key) {
            return c.clone();
        }
        let (channels, rate) = self.mix.as_ref().map(|m| (m.channels(), m.rate()))?;
        let data = self.file(path)?;
        let c = clip::Clip::decode(data, channels, rate).map(Arc::new);
        if let Some(c) = c.as_ref() {
            if self.clip_bytes + c.bytes() > CLIPS_BUDGET {
                self.clips.clear();
                self.clip_bytes = 0;
            }
            self.clip_bytes += c.bytes();
        }
        self.clips.insert(key, c.clone());
        c
    }

    pub fn enabled(&self) -> bool {
        self.sink.is_some()
    }

    /// The labels with sound files to play, as their tables write them, in order.
    pub fn labels(&self) -> Vec<String> {
        let mut v: Vec<String> = self.defs.values().filter(|d| !d.files.is_empty()).map(|d| d.name.clone()).collect();
        v.sort_by_key(|n| n.to_ascii_lowercase());
        v
    }

    /// Which of a label's files a play of it takes, by its index, at random as
    /// `play_label` chooses; with the file.
    pub fn choose_variant(&mut self, label: &str) -> Option<(usize, String)> {
        let files = self.def(label)?.files.clone();
        if files.is_empty() {
            return None;
        }
        let i = (self.random() % files.len() as u64) as usize;
        Some((i, files[i].clone()))
    }

    /// A sound file's bytes as the sound reads it (a .wav named that ships as .mp3, and
    /// the reverse; the program's own files too).
    pub fn file_bytes(&mut self, path: &str) -> Option<Arc<[u8]>> {
        self.file(path)
    }

    /// A sound file of the program's own, not in the game's archives, playable by `name`
    /// as if it were.
    pub fn add_file(&mut self, name: &str, data: Vec<u8>) {
        self.files.insert(name.to_ascii_lowercase(), Some(Arc::from(data)));
    }

    pub fn def(&self, label: &str) -> Option<&SoundDef> {
        self.defs.get(&label.to_ascii_lowercase())
    }

    fn random(&mut self) -> u64 {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        self.rng.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn file(&mut self, path: &str) -> Option<Arc<[u8]>> {
        let key = path.to_ascii_lowercase();
        if let Some(f) = self.files.get(&key) {
            return f.clone();
        }
        // Sounds named .wav sometimes ship only as .mp3, and the reverse.
        let mut names = vec![path.to_string()];
        let lower = path.to_ascii_lowercase();
        if let Some(stem) = lower.strip_suffix(".wav") {
            names.push(format!("{}.mp3", &path[..stem.len()]));
        } else if let Some(stem) = lower.strip_suffix(".mp3") {
            names.push(format!("{}.wav", &path[..stem.len()]));
        }
        let data: Option<Arc<[u8]>> = names.iter().find_map(|n| self.chain.read(n).ok()).map(Arc::from);
        if data.is_none() {
            log::debug!("missing sound {path}");
        }
        self.files.insert(key, data.clone());
        data
    }

    /// Distance attenuation: full volume inside MinDistance, falling off with distance,
    /// and silent past the cutoff.
    fn gain_at(&self, pos: Option<[f32; 3]>, (min, max, cutoff): (f32, f32, f32)) -> f32 {
        let Some(p) = pos else { return 1.0 };
        let d = ((p[0] - self.listener[0]).powi(2) + (p[1] - self.listener[1]).powi(2) + (p[2] - self.listener[2]).powi(2)).sqrt();
        if cutoff > 0.0 && d > cutoff {
            return 0.0;
        }
        let d = d.min(max.max(min));
        if d <= min.max(1.0) { 1.0 } else { min.max(1.0) / d }
    }

    /// Plays a labeled sound; `position` makes it 3D.  Returns an id for [`Audio::stop`].
    pub fn play_label(&mut self, label: &str, position: Option<[f32; 3]>) -> Option<u64> {
        if let Some(m) = self.midi_defs.get(&label.to_ascii_lowercase()).cloned() {
            return self.play_midi(&m.0, &m.1, m.2 / 127.0);
        }
        let n = self.def(label)?.files.len() as u64;
        if n == 0 {
            return None;
        }
        let i = (self.random() % n) as usize;
        self.play_label_variant(label, i, position)
    }

    /// Plays a label's first file over and over, not positioned.
    pub fn play_label_looping(&mut self, label: &str) -> Option<u64> {
        let def = self.def(label)?.clone();
        let file = def.files.first()?.clone();
        let id = self.play_file(&file, def.volume / 127.0, def.pitch, None, (def.min_distance, def.max_distance, def.cutoff), true);
        self.set_channel(id, def.channel)
    }

    /// Plays one of a label's files, looping, at `position` if the label is 3D.
    pub fn play_label_repeating(&mut self, label: &str, position: Option<[f32; 3]>) -> Option<u64> {
        let def = self.def(label)?.clone();
        if def.files.is_empty() {
            return None;
        }
        let file = def.files[(self.random() % def.files.len() as u64) as usize].clone();
        let pos = if def.has_flag("WANT3D") { position } else { None };
        let send = self.eax_rooms.get(&def.eax.to_ascii_lowercase()).copied();
        let id = self.play_file_send(&file, def.volume / 127.0, def.pitch, pos, (def.min_distance, def.max_distance, def.cutoff), true, send);
        self.set_channel(id, def.channel)
    }

    /// Plays one file of a label by index (for lines played in order).
    pub fn play_label_variant(&mut self, label: &str, index: usize, position: Option<[f32; 3]>) -> Option<u64> {
        let def = self.def(label)?.clone();
        let file = def.files.get(index)?.clone();
        let pitch = if def.has_flag("RANDOMPITCH") && def.pitch_variance > 0.0 {
            let r = (self.random() % 10001) as f32 / 10000.0 * 2.0 - 1.0;
            def.pitch + r * def.pitch_variance
        } else {
            def.pitch
        };
        let pos = if def.has_flag("WANT3D") { position } else { None };
        let send = self.eax_rooms.get(&def.eax.to_ascii_lowercase()).copied();
        let id = self.play_file_send(&file, def.volume / 127.0, pitch, pos, (def.min_distance, def.max_distance, def.cutoff), def.has_flag("LOOPING"), send);
        self.set_channel(id, def.channel)
    }

    /// Gives a voice its channel, at that channel's level.
    pub fn set_channel(&mut self, id: Option<u64>, channel: i32) -> Option<u64> {
        let id = id?;
        let ch = channel.clamp(0, 15) as usize;
        let level = self.channel_gain[ch];
        let sound = self.sound_volume;
        let gain = self.voices.iter().find(|v| v.id == id).map(|v| self.gain_at(v.position, v.distances)).unwrap_or(1.0);
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            v.channel = ch;
            v.set_volume(v.volume * gain * v.fade_level() * sound * level);
        }
        Some(id)
    }

    /// Sets the channels' volume group levels (0 to 1), for what is playing too.
    pub fn set_channel_gains(&mut self, gains: [f32; 16]) {
        if gains == self.channel_gain {
            return;
        }
        self.channel_gain = gains;
        if let Some(m) = self.music.as_ref() {
            m.set_volume(self.music_volume * self.script_music_volume * gains[7]);
        }
        for i in 0..self.voices.len() {
            let v = &self.voices[i];
            let g = if v.position.is_some() { self.gain_at(v.position, v.distances) } else { 1.0 };
            let v = &self.voices[i];
            v.set_volume(v.volume * g * v.fade_level() * self.sound_volume * gains[v.channel]);
        }
    }

    /// Plays a MIDI file with a DLS bank, looping.
    pub fn play_midi(&mut self, mid: &str, dls: &str, volume: f32) -> Option<u64> {
        let sink = self.sink.as_ref()?;
        let mixer = sink.mixer().clone();
        let bank = match self.banks.get(&dls.to_ascii_lowercase()) {
            Some(b) => b.clone(),
            None => {
                let b = self.chain.read(dls).ok().and_then(|d| midi::Bank::parse(&d)).map(Arc::new);
                self.banks.insert(dls.to_ascii_lowercase(), b.clone());
                b
            }
        }?;
        let song = match self.songs.get(&mid.to_ascii_lowercase()) {
            Some(s) => s.clone(),
            None => {
                let s = self.chain.read(mid).ok().and_then(|d| midi::Song::parse(&d)).map(Arc::new);
                self.songs.insert(mid.to_ascii_lowercase(), s.clone());
                s
            }
        }?;
        let player = Player::connect_new(&mixer);
        player.set_volume(volume * self.sound_volume);
        player.append(midi::Player::new(bank, song, 1.0));
        let id = self.next_id;
        self.next_id += 1;
        self.voices.push(Voice { id, out: Out::Player(player), position: None, volume, distances: (0.0, 0.0, 0.0), fade: None, channel: 0, cone: None });
        Some(id)
    }

    /// Plays a sound file with a volume from 0 to 1.
    pub fn play_file(&mut self, path: &str, volume: f32, pitch: f32, position: Option<[f32; 3]>, distances: (f32, f32, f32), looping: bool) -> Option<u64> {
        self.play_file_send(path, volume, pitch, position, distances, looping, None)
    }

    /// Plays a file, a 3D one sending to the sound environment at `send` millibels.
    #[allow(clippy::too_many_arguments)]
    fn play_file_send(&mut self, path: &str, volume: f32, pitch: f32, position: Option<[f32; 3]>, distances: (f32, f32, f32), looping: bool, send: Option<f32>) -> Option<u64> {
        let sink = self.sink.as_ref()?;
        let gain = self.gain_at(position, distances);
        if position.is_some() && gain <= 0.0 && !looping {
            return None;
        }
        let mixer = sink.mixer().clone();
        let volume_now = volume * gain * self.sound_volume;
        let out = if let Some((clip, mix)) = self.clip(path).zip(self.mix.clone()) {
            // A 3D sound sends to the environment's reverberation, at its send level.
            let reverberates = self.environmental_effects && self.environment.is_some() && position.is_some();
            let send = send.filter(|_| reverberates).map_or(0.0, reverb::level);
            Out::Mixed(mix.clone(), mix.play(&clip, pitch, looping, volume_now, send))
        } else {
            // Too long to keep: streamed from its file, at its own rate, unreverberated.
            let player = Player::connect_new(&mixer);
            let data = self.file(path)?;
            let decoder = match Decoder::new(Cursor::new(data)) {
                Ok(d) => d,
                Err(e) => {
                    log::warn!("sound {path}: {e}");
                    return None;
                }
            };
            player.set_speed(pitch.max(0.01));
            player.set_volume(volume_now);
            if looping {
                player.append(decoder.repeat_infinite());
            } else {
                player.append(decoder);
            }
            Out::Player(player)
        };
        let id = self.next_id;
        self.next_id += 1;
        self.voices.push(Voice { id, out, position, volume, distances, fade: None, channel: 0, cone: None });
        Some(id)
    }

    /// Points a voice's sound cone: full volume within half the inside angle of
    /// `dir`, `outside_volume` (0 to 127) beyond half the outside angle, and between
    /// them in proportion, as a directional sound source's cone is heard.
    pub fn set_cone(&mut self, id: u64, inside: f32, outside: f32, outside_volume: i32, dir: [f32; 3]) {
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            v.cone = Some(((inside / 2.0).to_radians(), (outside.max(inside) / 2.0).to_radians(), outside_volume.clamp(0, 127) as f32 / 127.0, dir));
        }
    }

    fn cone_gain(&self, v: &Voice) -> f32 {
        let (Some((inside, outside, out_gain, dir)), Some(p)) = (v.cone, v.position) else { return 1.0 };
        let to = [self.listener[0] - p[0], self.listener[1] - p[1], self.listener[2] - p[2]];
        let (lt, ld) = ((to[0] * to[0] + to[1] * to[1] + to[2] * to[2]).sqrt(), (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt());
        if lt <= 0.0 || ld <= 0.0 {
            return 1.0;
        }
        let a = ((to[0] * dir[0] + to[1] * dir[1] + to[2] * dir[2]) / (lt * ld)).clamp(-1.0, 1.0).acos();
        if a <= inside {
            1.0
        } else if a >= outside {
            out_gain
        } else {
            1.0 + (out_gain - 1.0) * (a - inside) / (outside - inside).max(1e-6)
        }
    }

    /// Moves a playing voice to `ms` milliseconds into its sound (where its source
    /// can seek).
    pub fn seek(&mut self, id: u64, ms: i32) {
        if let Some(v) = self.voices.iter().find(|v| v.id == id) {
            let at = std::time::Duration::from_millis(ms.max(0) as u64);
            match &v.out {
                Out::Mixed(m, h) => m.seek(*h, at),
                Out::Player(p) => {
                    if let Err(e) = p.try_seek(at) {
                        log::debug!("seeking a sound: {e}");
                    }
                }
            }
        }
    }

    /// Moves the music playing to `ms` milliseconds into its piece.
    pub fn seek_music(&mut self, ms: i32) {
        if let Some(m) = self.music.as_ref() {
            if let Err(e) = m.try_seek(std::time::Duration::from_millis(ms.max(0) as u64)) {
                log::debug!("seeking the music: {e}");
            }
        }
    }

    pub fn stop(&mut self, id: u64) {
        self.voices.retain(|v| v.id != id);
    }

    /// Fades a voice in from silence over `ms` milliseconds.
    pub fn fade_in(&mut self, id: u64, ms: f32) {
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            v.fade = Some((std::time::Instant::now(), ms / 1000.0, 0.0, 1.0));
        }
    }

    /// Fades a voice out over `ms` milliseconds and stops it.
    pub fn fade_out(&mut self, id: u64, ms: f32) {
        if ms <= 0.0 {
            return self.stop(id);
        }
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            let level = v.fade_level();
            v.fade = Some((std::time::Instant::now(), ms / 1000.0 * level, level, 0.0));
        }
    }

    pub fn is_playing(&self, id: u64) -> bool {
        self.voices.iter().any(|v| v.id == id && !v.done())
    }

    pub fn set_position(&mut self, id: u64, position: [f32; 3]) {
        if let Some(v) = self.voices.iter_mut().find(|v| v.id == id) {
            v.position = Some(position);
        }
    }

    /// Length of a sound file in milliseconds, when its format reports one.
    pub fn file_duration_ms(&mut self, path: &str) -> Option<u32> {
        let data = self.file(path)?;
        let d = Decoder::new(Cursor::new(data)).ok()?;
        if let Some(t) = d.total_duration() {
            return Some(t.as_millis() as u32);
        }
        // Formats without a length in their header (MP3) are decoded and counted.
        let (rate, channels) = (d.sample_rate().get() as u64, d.channels().get() as u64);
        let samples = d.count() as u64;
        Some((samples * 1000 / (rate * channels).max(1)) as u32)
    }

    /// Plays a semicolon-separated list of music files in order, from `start`.
    pub fn play_music(&mut self, list: &str, random: bool, start: usize) {
        self.playlist = list.split(';').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
        if self.playlist.is_empty() {
            return;
        }
        self.playlist_pos = if random { (self.random() % self.playlist.len() as u64) as usize } else { start % self.playlist.len() };
        self.start_track();
    }

    fn start_track(&mut self) {
        let Some(sink) = self.sink.as_ref() else { return };
        let mixer = sink.mixer().clone();
        let Some(path) = self.playlist.get(self.playlist_pos).cloned() else { return };
        self.music = None;
        let Some(data) = self.file(&path) else { return };
        match Decoder::new(Cursor::new(data)) {
            Ok(d) => {
                let p = Player::connect_new(&mixer);
                p.set_volume(self.music_volume * self.script_music_volume);
                p.append(d);
                self.music = Some(p);
            }
            Err(e) => log::warn!("music {path}: {e}"),
        }
    }

    pub fn stop_music(&mut self) {
        self.music = None;
        if !self.playlist.is_empty() {
            self.stopped = Some((std::mem::take(&mut self.playlist), self.playlist_pos));
        }
    }

    /// Plays what StopMusic stopped (ResumeMusic).
    pub fn resume_music(&mut self) {
        if let Some((list, pos)) = self.stopped.take() {
            self.playlist = list;
            self.playlist_pos = pos;
            self.start_track();
        }
    }

    /// Plays a piece once, then returns to the music it interrupted (PlayThematicMusic).
    pub fn play_thematic(&mut self, path: &str) {
        if self.before_thematic.is_none() {
            self.before_thematic = Some((std::mem::take(&mut self.playlist), self.playlist_pos));
        }
        self.playlist = vec![path.to_string()];
        self.playlist_pos = 0;
        self.start_track();
    }

    /// Ends a thematic piece and returns to the music before it (EndThematicMusic).
    pub fn end_thematic(&mut self) {
        if let Some((list, pos)) = self.before_thematic.take() {
            self.playlist = list;
            self.playlist_pos = pos;
            if self.playlist.is_empty() {
                self.music = None;
            } else {
                self.start_track();
            }
        }
    }

    /// The script's music volume (SetMusicVolume: 0 to 127).
    pub fn set_script_music_volume(&mut self, volume: f32) {
        self.script_music_volume = volume.clamp(0.0, 1.0);
        if let Some(m) = self.music.as_ref() {
            m.set_volume(self.music_volume * self.script_music_volume);
        }
    }

    /// Sets the sound effect and music volumes (0 to 1), for what is playing too.
    pub fn set_volumes(&mut self, sound: f32, music: f32) {
        if (sound, music) == (self.sound_volume, self.music_volume) {
            return;
        }
        self.sound_volume = sound;
        self.music_volume = music;
        if let Some(m) = self.music.as_ref() {
            m.set_volume(music * self.script_music_volume);
        }
        for i in 0..self.voices.len() {
            let v = &self.voices[i];
            let g = if v.position.is_some() { self.gain_at(v.position, v.distances) } else { 1.0 };
            let v = &self.voices[i];
            v.set_volume(v.volume * g * v.fade_level() * sound * self.channel_gain[v.channel.min(15)]);
        }
    }

    /// Moves the listener, updates 3D volumes, and advances the playlist.
    pub fn update(&mut self, listener: [f32; 3]) {
        self.listener = listener;
        self.voices.retain(|v| !v.done() && !v.fade.is_some_and(|(start, secs, _, to)| to == 0.0 && start.elapsed().as_secs_f32() >= secs));
        for i in 0..self.voices.len() {
            let v = &self.voices[i];
            if v.position.is_some() || v.fade.is_some() {
                let g = self.gain_at(v.position, v.distances) * self.cone_gain(v);
                let v = &self.voices[i];
                v.set_volume(v.volume * g * v.fade_level() * self.sound_volume * self.channel_gain[v.channel.min(15)]);
            }
        }
        if self.music.as_ref().is_some_and(|m| m.empty()) && !self.playlist.is_empty() {
            // A thematic piece plays once.
            if self.before_thematic.is_some() {
                self.end_thematic();
                return;
            }
            self.playlist_pos = (self.playlist_pos + 1) % self.playlist.len();
            self.start_track();
        }
    }
}
