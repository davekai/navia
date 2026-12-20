//! Autoplay's memory: the play log with its counts, the songs it suggested last, the rows passed over, and Suggest Less.
//! songs this library doesn't have are dropped. an import adds the plays to the ones here and takes the rest from the file.
//! [`join_history`] adds it all up.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, Transaction, params};
use serde_json::{Map, Value, json};

use crate::Result;
use crate::engine::AutoplayMode;
use crate::engine::playlog::{Counted, Ended, Origin, counted};
use crate::client::account_id::canonical;
use crate::library::new_ids::rewrite;
use crate::library::Library;

/// the newest plays kept in a file, about 20 MB of it.
const PLAYS_MAX: usize = 200_000;

struct Table {
    key: &'static str,
    from: &'static str,
    columns: &'static [&'static str],
    /// what leaves the log's open row out, and the newest plays first when there are too many.
    rest: &'static str,
}

const PLAY_LOG: Table = Table {
    key: "play_log",
    from: "play_event",
    columns: &["song_id", "artist_id", "session", "started_ms", "ended_ms", "heard_ms", "duration_ms", "ended", "origin", "mode"],
    rest: "WHERE ended IS NOT NULL ORDER BY started_ms DESC, id DESC",
};
const SONG_STATS: Table = Table { key: "song_stats", from: "song_stat", columns: &["song_id", "completions", "early_skips", "late_skips", "last_completed_ms", "last_early_skip_ms"], rest: "ORDER BY song_id" };
const ARTIST_STATS: Table = Table { key: "artist_stats", from: "artist_stat", columns: &["artist_id", "completions", "early_skips", "late_skips"], rest: "ORDER BY artist_id" };
const SHOWN: Table = Table { key: "shown", from: "autoplay_shown", columns: &["song_id", "lead", "shown_ms", "mode", "place", "track"], rest: "ORDER BY place" };
const PASSED: Table = Table { key: "passed", from: "autoplay_passed", columns: &["song_id", "at_ms"], rest: "ORDER BY at_ms, rowid" };
const SUGGEST_LESS: Table = Table { key: "not_recommended", from: "not_recommended", columns: &["kind", "id", "name", "artist", "added_at"], rest: "ORDER BY added_at, id" };

impl Table {
    /// whether a library has it with every column read here.
    fn is_in(&self, c: &Connection) -> Result<bool> {
        let have: HashSet<String> = column(c, &format!("SELECT name FROM pragma_table_info('{}')", self.from))?;
        Ok(self.columns.iter().all(|name| have.contains(*name)))
    }

    fn read(&self, c: &Connection) -> Result<Value> {
        let mut st = c.prepare(&format!("SELECT {} FROM {} {} LIMIT {PLAYS_MAX}", self.columns.join(", "), self.from, self.rest))?;
        let rows = st.query_map([], |r| (0..self.columns.len()).map(|i| Ok(to_json(r.get_ref(i)?))).collect::<rusqlite::Result<Vec<Value>>>())?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(json!({ "columns": self.columns, "rows": rows }))
    }

    /// the file's rows by column name, so an added or moved column doesn't matter.
    fn rows<'a>(&self, section: &'a Value) -> Vec<Row<'a>> {
        let Some(table) = section.get(self.key) else { return Vec::new() };
        let columns: HashMap<&str, usize> = table.get("columns").and_then(Value::as_array).into_iter().flatten().enumerate().filter_map(|(i, c)| Some((c.as_str()?, i))).collect();
        let columns = std::rc::Rc::new(columns);
        let rows = table.get("rows").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_array).take(PLAYS_MAX);
        rows.map(|cells| Row { cells, columns: columns.clone() }).collect()
    }
}

fn to_json(v: ValueRef) -> Value {
    match v {
        ValueRef::Integer(n) => n.into(),
        ValueRef::Real(n) => n.into(),
        ValueRef::Text(t) => String::from_utf8_lossy(t).into(),
        ValueRef::Null | ValueRef::Blob(_) => Value::Null,
    }
}

struct Row<'a> {
    cells: &'a [Value],
    columns: std::rc::Rc<HashMap<&'a str, usize>>,
}

impl<'a> Row<'a> {
    fn cell(&self, column: &str) -> Option<&'a Value> {
        self.cells.get(*self.columns.get(column)?)
    }

    fn text(&self, column: &str) -> Option<&'a str> {
        self.cell(column)?.as_str()
    }

    fn number(&self, column: &str) -> Option<i64> {
        self.cell(column)?.as_i64().filter(|n| *n >= 0)
    }
}

pub fn song_ids(section: &Value) -> HashSet<&str> {
    let all = [&PLAY_LOG, &SONG_STATS, &SHOWN].map(|table| table.rows(section)).into_iter().flatten().filter_map(|row| row.text("song_id"));
    let less = SUGGEST_LESS.rows(section).into_iter().filter(|row| row.text("kind") == Some("song")).filter_map(|row| row.text("id"));
    all.chain(less).collect()
}

pub fn export(db: &Library) -> Result<Value> {
    db.read(|c| {
        let mut section = Map::new();
        for table in [&PLAY_LOG, &SONG_STATS, &ARTIST_STATS, &SHOWN, &PASSED, &SUGGEST_LESS] {
            section.insert(table.key.into(), table.read(c)?);
        }
        Ok(Value::Object(section))
    })
}

/// adds what another library of this account remembers, each play once. `theirs` may be an older version's. `since`: when that
/// was done before, so that what was taken out of Suggest Less here meanwhile stays out.
pub fn join_history(db: &Library, theirs: &Connection, now_ms: i64, since: Option<i64>) -> Result<()> {
    let mut section = Map::new();
    for table in [&PLAY_LOG, &SONG_STATS, &ARTIST_STATS, &SHOWN, &SUGGEST_LESS] {
        if table.is_in(theirs)? {
            section.insert(table.key.into(), table.read(theirs)?);
        }
    }
    let mut section = Value::Object(section);
    if let (Some(since), Some(rows)) = (since, section.pointer_mut("/not_recommended/rows").and_then(Value::as_array_mut)) {
        let added = SUGGEST_LESS.columns.iter().position(|c| *c == "added_at").expect("its column");
        rows.retain(|row| row.get(added).and_then(Value::as_i64).is_some_and(|at| at > since));
    }
    let mut ids: Vec<String> = song_ids(&section).into_iter().map(str::to_string).collect();
    ids.extend(SUGGEST_LESS.rows(&section).iter().filter_map(|r| r.text("id")).map(str::to_string));
    let here = db.ids_here(ids.iter().map(String::as_str))?;
    if !here.is_empty() {
        rewrite(&mut section, &here);
    }
    take(db, &section, now_ms, true)
}

pub fn import(db: &Library, section: &Value, now_ms: i64) -> Result<()> {
    take(db, section, now_ms, false)
}

/// `joining` another library of this account adds everything up, and a song this one doesn't have is one it hasn't read yet, so
/// what is kept about it comes along too. a file adds only its plays, and the rest takes the place of what is here.
fn take(db: &Library, section: &Value, now_ms: i64, joining: bool) -> Result<()> {
    db.write_quiet(|tx| {
        let (mut songs, mut artists) = (column(tx, "SELECT id FROM song")?, column(tx, "SELECT id FROM artist")?);
        if joining {
            let less = SUGGEST_LESS.rows(section);
            let named = |kind: &str| less.iter().filter(|r| r.text("kind") == Some(kind)).filter_map(|r| r.text("id")).map(str::to_string).collect::<Vec<_>>();
            songs.extend([&PLAY_LOG, &SONG_STATS, &SHOWN].into_iter().flat_map(|t| t.rows(section)).filter_map(|r| r.text("song_id")).map(str::to_string).chain(named("song")));
            artists.extend(named("artist"));
        }
        import_plays(tx, section, &songs, now_ms)?;
        import_shown(tx, section, &songs, joining)?;
        if !joining && section.get(PASSED.key).is_some() {
            tx.execute("DELETE FROM autoplay_passed", [])?;
        }
        import_passed(tx, section, &songs, now_ms)?;
        if !joining && section.get(SUGGEST_LESS.key).is_some() {
            tx.execute("DELETE FROM not_recommended", [])?;
        }
        import_suggest_less(tx, section, &songs, &artists)
    })
}

fn column(c: &Connection, sql: &str) -> Result<HashSet<String>> {
    Ok(c.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

#[derive(Clone)]
struct Play {
    song: String,
    artist: Option<String>,
    session: i64,
    started_ms: i64,
    ended_ms: Option<i64>,
    heard_ms: Option<i64>,
    duration_ms: Option<i64>,
    ended: Option<String>,
    origin: String,
    mode: Option<String>,
    imported: bool,
}

impl Play {
    fn counted(&self) -> Option<Counted> {
        let origin = match self.origin.as_str() {
            "along" => Origin::Along,
            "autoplay" => Origin::Autoplay(AutoplayMode::Navia),
            _ => Origin::User,
        };
        counted(origin, self.ended.as_deref().and_then(Ended::parse), self.heard_ms.map(|ms| ms.max(0) as u64))
    }
}

#[derive(Clone, Default, PartialEq)]
struct Counts {
    completions: i64,
    early_skips: i64,
    late_skips: i64,
    completed_ms: Option<i64>,
    early_skip_ms: Option<i64>,
}

impl Counts {
    fn add(&mut self, what: Counted, at: Option<i64>) {
        match what {
            Counted::Completed => {
                self.completions += 1;
                self.completed_ms = self.completed_ms.max(at);
            }
            Counted::EarlySkip => {
                self.early_skips += 1;
                self.early_skip_ms = self.early_skip_ms.max(at);
            }
            Counted::LateSkip => self.late_skips += 1,
        }
    }

    /// counts that each cover all or part of the same plays: the larger is closer to the truth, and adding them would
    /// count plays twice.
    fn at_least(&mut self, other: &Counts) {
        self.completions = self.completions.max(other.completions);
        self.early_skips = self.early_skips.max(other.early_skips);
        self.late_skips = self.late_skips.max(other.late_skips);
        self.completed_ms = self.completed_ms.max(other.completed_ms);
        self.early_skip_ms = self.early_skip_ms.max(other.early_skip_ms);
    }
}

type Tally = BTreeMap<String, Counts>;

fn plays_here(tx: &Transaction) -> Result<Vec<Play>> {
    let mut st = tx.prepare(&format!("SELECT {} FROM play_event ORDER BY id", PLAY_LOG.columns.join(", ")))?;
    let rows = st.query_map([], |r| {
        Ok(Play { song: r.get(0)?, artist: r.get(1)?, session: r.get(2)?, started_ms: r.get(3)?, ended_ms: r.get(4)?, heard_ms: r.get(5)?, duration_ms: r.get(6)?, ended: r.get(7)?, origin: r.get(8)?, mode: r.get(9)?, imported: false })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn play_from(row: &Row, songs: &HashSet<String>, now_ms: i64) -> Option<Play> {
    let song = row.text("song_id").filter(|id| songs.contains(*id))?;
    Some(Play {
        song: song.to_string(),
        artist: row.text("artist_id").map(str::to_string),
        session: row.number("session")?,
        // a clock set wrong there would make an old play the newest one here.
        started_ms: row.number("started_ms").filter(|at| *at <= now_ms)?,
        ended_ms: row.number("ended_ms"),
        heard_ms: row.number("heard_ms"),
        duration_ms: row.number("duration_ms"),
        ended: Some(row.text("ended").filter(|e| Ended::parse(e).is_some())?.to_string()),
        origin: row.text("origin").filter(|o| matches!(*o, "user" | "autoplay" | "along"))?.to_string(),
        mode: row.text("mode").filter(|m| AutoplayMode::parse(m).is_some()).map(str::to_string),
        imported: true,
    })
}

/// merges the file's plays into the log in time order, each once, and counts them again.
fn import_plays(tx: &Transaction, section: &Value, songs: &HashSet<String>, now_ms: i64) -> Result<()> {
    let mut plays = plays_here(tx)?;
    // one play, whichever form of the song's id it was written down with.
    let mut have: HashMap<(String, i64), i64> = plays.iter().map(|p| ((canonical(&p.song), p.started_ms), p.session)).collect();
    // a session that is partly here already goes on in the one here.
    let mut same_session: HashMap<i64, i64> = HashMap::new();
    let mut new = Vec::new();
    for play in PLAY_LOG.rows(section).iter().filter_map(|row| play_from(row, songs, now_ms)) {
        match have.entry((canonical(&play.song), play.started_ms)) {
            std::collections::hash_map::Entry::Occupied(here) => {
                if *here.get() >= 0 {
                    same_session.insert(play.session, *here.get());
                }
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(-1);
                new.push(play);
            }
        }
    }
    let mut song_counts = stored_counts(tx, &SONG_STATS)?;
    let mut artist_counts = stored_counts(tx, &ARTIST_STATS)?;
    let before = (song_counts.clone(), artist_counts.clone());
    if !new.is_empty() {
        plays.extend(new);
        plays.sort_by_key(|p| p.started_ms);
        write_plays(tx, &plays, &same_session)?;
        let (mut by_song, mut by_artist) = (Tally::new(), Tally::new());
        for play in &plays {
            let Some(what) = play.counted() else { continue };
            by_song.entry(play.song.clone()).or_default().add(what, play.ended_ms);
            if let Some(artist) = play.artist.as_ref().filter(|a| !a.is_empty()) {
                by_artist.entry(artist.clone()).or_default().add(what, play.ended_ms);
            }
        }
        merge_counts(&mut song_counts, by_song);
        merge_counts(&mut artist_counts, by_artist);
    }
    // a file can count plays its log no longer lists.
    merge_counts(&mut song_counts, file_counts(&SONG_STATS, section, |id| songs.contains(id)));
    let known_artists: HashSet<String> = plays.iter().filter_map(|p| p.artist.clone()).collect();
    merge_counts(&mut artist_counts, file_counts(&ARTIST_STATS, section, |id| known_artists.contains(id)));
    if (&song_counts, &artist_counts) == (&before.0, &before.1) {
        return Ok(());
    }
    let mut st = tx.prepare("INSERT OR REPLACE INTO song_stat(song_id, completions, early_skips, late_skips, last_completed_ms, last_early_skip_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
    for (id, n) in &song_counts {
        st.execute(params![id, n.completions, n.early_skips, n.late_skips, n.completed_ms, n.early_skip_ms])?;
    }
    let mut st = tx.prepare("INSERT OR REPLACE INTO artist_stat(artist_id, completions, early_skips, late_skips) VALUES (?1, ?2, ?3, ?4)")?;
    for (id, n) in &artist_counts {
        st.execute(params![id, n.completions, n.early_skips, n.late_skips])?;
    }
    Ok(())
}

fn merge_counts(into: &mut Tally, from: Tally) {
    for (id, n) in from {
        into.entry(id).or_default().at_least(&n);
    }
}

fn stored_counts(tx: &Transaction, table: &Table) -> Result<Tally> {
    let section = json!({ table.key: table.read(tx)? });
    Ok(file_counts(table, &section, |_| true))
}

fn file_counts(table: &Table, section: &Value, keep: impl Fn(&str) -> bool) -> Tally {
    let mut tally = Tally::new();
    for row in table.rows(section) {
        let Some(id) = row.text(table.columns[0]).filter(|id| keep(id)) else { continue };
        let number = |column| row.number(column).unwrap_or(0);
        // a song can be there twice, from before and after its id changed.
        let sum = tally.entry(id.to_string()).or_default();
        sum.completions += number("completions");
        sum.early_skips += number("early_skips");
        sum.late_skips += number("late_skips");
        sum.completed_ms = sum.completed_ms.max(row.number("last_completed_ms"));
        sum.early_skip_ms = sum.early_skip_ms.max(row.number("last_early_skip_ms"));
    }
    tally
}

/// the log is read by row order, so it is written again in time order. sessions are numbered again too, so one from
/// another computer never joins one here. the newest play's session keeps the highest number, where the next one starts.
fn write_plays(tx: &Transaction, plays: &[Play], same_session: &HashMap<i64, i64>) -> Result<()> {
    let key = |p: &Play| match same_session.get(&p.session).filter(|_| p.imported) {
        Some(here) => (false, *here),
        None => (p.imported, p.session),
    };
    let mut numbers: HashMap<(bool, i64), i64> = HashMap::new();
    for play in plays {
        let next = numbers.len() as i64 + 1;
        numbers.entry(key(play)).or_insert(next);
    }
    if let Some(last) = plays.last() {
        let top = numbers.len() as i64 + 1;
        numbers.insert(key(last), top);
    }
    tx.execute("DELETE FROM play_event", [])?;
    let mut st = tx.prepare("INSERT INTO play_event(song_id, artist_id, session, started_ms, ended_ms, heard_ms, duration_ms, ended, origin, mode) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)")?;
    for play in plays {
        st.execute(params![play.song, play.artist, numbers[&key(play)], play.started_ms, play.ended_ms, play.heard_ms, play.duration_ms, play.ended, play.origin, play.mode])?;
    }
    Ok(())
}

/// the file's list in place of the one here, or both in the order they were suggested. only as many as are remembered stay.
/// files of earlier versions have no place and order them by when they were shown.
fn import_shown(tx: &Transaction, section: &Value, songs: &HashSet<String>, joining: bool) -> Result<()> {
    type Shown = (i64, i64, String, String, String, Option<String>);
    if section.get(SHOWN.key).is_none() {
        return Ok(());
    }
    let mut list: Vec<Shown> = match joining {
        false => Vec::new(),
        true => tx.prepare("SELECT shown_ms, place, song_id, lead, mode, track FROM autoplay_shown")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?.collect::<rusqlite::Result<_>>()?,
    };
    for row in SHOWN.rows(section) {
        let (Some(song), Some(lead), Some(at), Some(mode)) = (row.text("song_id"), row.text("lead"), row.number("shown_ms"), row.text("mode")) else { continue };
        if songs.contains(song) && AutoplayMode::parse(mode).is_some() {
            list.push((at, row.number("place").unwrap_or(0), song.into(), lead.into(), mode.into(), row.text("track").map(str::to_string)));
        }
    }
    // a song both lists have counts once, as suggested last.
    let mut last: HashMap<String, usize> = HashMap::new();
    for (i, shown) in list.iter().enumerate() {
        last.entry(shown.2.clone()).and_modify(|at| if list[*at].0 < shown.0 { *at = i }).or_insert(i);
    }
    let mut i = 0;
    list.retain(|shown| {
        i += 1;
        last[&shown.2] == i - 1
    });
    // the file's places are its order. between two lists only the times can be compared.
    if !joining && list.iter().any(|s| s.1 > 0) { list.sort_by_key(|s| s.1) } else { list.sort_by_key(|s| (s.0, s.1)) }
    tx.execute("DELETE FROM autoplay_shown", [])?;
    let mut st = tx.prepare("INSERT OR REPLACE INTO autoplay_shown(song_id, lead, shown_ms, mode, place, track) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
    for (place, (at, _, song, lead, mode, track)) in list.iter().enumerate() {
        st.execute(params![song, lead, at, mode, place as i64 + 1, track])?;
    }
    crate::engine::offers::trim(tx)
}

fn import_passed(tx: &Transaction, section: &Value, songs: &HashSet<String>, now_ms: i64) -> Result<()> {
    let mut st = tx.prepare("INSERT INTO autoplay_passed(song_id, at_ms) SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM autoplay_passed WHERE song_id = ?1 AND at_ms = ?2)")?;
    for row in PASSED.rows(section) {
        let (Some(song), Some(at)) = (row.text("song_id"), row.number("at_ms")) else { continue };
        if songs.contains(song) && at <= now_ms {
            st.execute(params![song, at])?;
        }
    }
    Ok(())
}

/// a song with another id here is found by its name and artist, as its other versions are.
fn import_suggest_less(tx: &Transaction, section: &Value, songs: &HashSet<String>, artists: &HashSet<String>) -> Result<()> {
    let rows = SUGGEST_LESS.rows(section);
    let version = |row: &Row| crate::autoplay::version_key(row.text("name").unwrap_or_default(), row.text("artist").unwrap_or_default());
    let lost: HashSet<String> = rows.iter().filter(|r| r.text("kind") == Some("song") && !r.text("name").unwrap_or_default().is_empty() && r.text("id").is_some_and(|id| !songs.contains(id))).map(&version).collect();
    let mut found: HashMap<String, String> = HashMap::new();
    if !lost.is_empty() {
        let mut st = tx.prepare("SELECT data FROM song ORDER BY rowid")?;
        let mut all = st.query([])?;
        while let Some(r) = all.next()? {
            let Ok(song) = serde_json::from_str::<crate::client::Song>(r.get_ref(0)?.as_str().unwrap_or_default()) else { continue };
            let key = crate::autoplay::song_version(&song);
            if lost.contains(&key) {
                found.entry(key).or_insert(song.id);
            }
        }
    }
    let mut st = tx.prepare("INSERT OR IGNORE INTO not_recommended(kind, id, name, artist, version, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
    for row in &rows {
        let (Some(kind), Some(id)) = (row.text("kind"), row.text("id")) else { continue };
        let (name, artist) = (row.text("name").unwrap_or_default(), row.text("artist").unwrap_or_default());
        let added = row.number("added_at").unwrap_or(0);
        match kind {
            "song" => {
                let version = version(row);
                if let Some(id) = songs.get(id).or_else(|| found.get(&version)) {
                    st.execute(params![kind, id, name, artist, version, added])?;
                }
            }
            "artist" if artists.contains(id) => {
                st.execute(params![kind, id, name, artist, "", added])?;
            }
            _ => {}
        }
    }
    Ok(())
}
