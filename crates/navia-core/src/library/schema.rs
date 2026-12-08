//! SQLite schema and migrations. `PRAGMA user_version` holds the applied migration count.

use rusqlite::Connection;

use crate::error::Result;

const FTS_OPTIONS: &str = "content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2', prefix='2 3'";

/// Migrations in order. Never edit an entry once shipped; append a new one.
fn migrations() -> Vec<String> {
    vec![format!(
        "CREATE TABLE library (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL
        );
        CREATE TABLE artist (
            rowid INTEGER PRIMARY KEY,
            id TEXT NOT NULL UNIQUE,
            name TEXT NOT NULL,
            sort_name TEXT NOT NULL,
            album_count INTEGER NOT NULL DEFAULT 0,
            starred TEXT,
            content_hash TEXT NOT NULL,
            data TEXT NOT NULL
        );
        CREATE INDEX idx_artist_sort ON artist(sort_name);
        CREATE TABLE artist_library (
            artist_rowid INTEGER NOT NULL REFERENCES artist(rowid) ON DELETE CASCADE,
            library_id TEXT NOT NULL,
            generation INTEGER NOT NULL,
            PRIMARY KEY (artist_rowid, library_id)
        ) WITHOUT ROWID;
        CREATE INDEX idx_artist_library ON artist_library(library_id, generation);
        CREATE TABLE album (
            rowid INTEGER PRIMARY KEY,
            id TEXT NOT NULL UNIQUE,
            library_id TEXT NOT NULL,
            name TEXT NOT NULL,
            sort_name TEXT NOT NULL,
            artist TEXT,
            artist_id TEXT,
            year INTEGER,
            created TEXT,
            play_count INTEGER NOT NULL DEFAULT 0,
            played TEXT,
            starred TEXT,
            generation INTEGER NOT NULL,
            content_hash TEXT NOT NULL,
            data TEXT NOT NULL
        );
        CREATE INDEX idx_album_library ON album(library_id, generation);
        CREATE INDEX idx_album_sort ON album(sort_name);
        CREATE INDEX idx_album_artist ON album(artist_id);
        CREATE INDEX idx_album_created ON album(created);
        CREATE TABLE song (
            rowid INTEGER PRIMARY KEY,
            id TEXT NOT NULL UNIQUE,
            library_id TEXT NOT NULL,
            title TEXT NOT NULL,
            sort_name TEXT NOT NULL,
            album_id TEXT,
            artist_id TEXT,
            track INTEGER,
            disc INTEGER,
            year INTEGER,
            duration INTEGER,
            created TEXT,
            play_count INTEGER NOT NULL DEFAULT 0,
            played TEXT,
            starred TEXT,
            generation INTEGER NOT NULL,
            content_hash TEXT NOT NULL,
            data TEXT NOT NULL
        );
        CREATE INDEX idx_song_library ON song(library_id, generation);
        CREATE INDEX idx_song_album ON song(album_id, disc, track);
        CREATE INDEX idx_song_artist ON song(artist_id);
        CREATE INDEX idx_song_sort ON song(sort_name);
        CREATE INDEX idx_song_created ON song(created);
        CREATE VIRTUAL TABLE fts_artist USING fts5(name, {FTS_OPTIONS});
        CREATE VIRTUAL TABLE fts_album USING fts5(name, artist, {FTS_OPTIONS});
        CREATE VIRTUAL TABLE fts_song USING fts5(title, artist, album, album_artist, {FTS_OPTIONS});
        CREATE TABLE sync_state (
            library_id TEXT PRIMARY KEY,
            generation INTEGER NOT NULL DEFAULT 0,
            active INTEGER NOT NULL DEFAULT 0,
            phase TEXT NOT NULL DEFAULT 'artists',
            offset INTEGER NOT NULL DEFAULT 0,
            scan_marker TEXT,
            hold_removal INTEGER NOT NULL DEFAULT 0,
            pending_shrink INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);"
    ),
    // Local copy of playlists, and plays waiting to reach the server.
    "CREATE TABLE playlist (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        sort_name TEXT NOT NULL,
        song_count INTEGER NOT NULL DEFAULT 0,
        changed TEXT,
        readonly INTEGER NOT NULL DEFAULT 0,
        data TEXT NOT NULL
    );
    CREATE INDEX idx_playlist_sort ON playlist(sort_name);
    CREATE TABLE playlist_song (
        playlist_id TEXT NOT NULL REFERENCES playlist(id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        song_id TEXT NOT NULL,
        data TEXT NOT NULL,
        PRIMARY KEY (playlist_id, position)
    ) WITHOUT ROWID;
    CREATE INDEX idx_playlist_song_song ON playlist_song(song_id);
    CREATE TABLE unsent_play (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        song_id TEXT NOT NULL,
        played_at_ms INTEGER NOT NULL
    );".to_string(),
    // Song list sorting walks these instead of sorting the table for every page.
    "CREATE INDEX idx_song_plays ON song(play_count DESC, sort_name);
    CREATE INDEX idx_song_year ON song(year DESC, sort_name);
    CREATE INDEX idx_song_duration ON song(duration DESC, sort_name);
    CREATE INDEX idx_song_artist_name ON song(lower(coalesce(json_extract(data, '$.displayArtist'), json_extract(data, '$.artist'), '')), sort_name);
    CREATE INDEX idx_song_album_name ON song(lower(coalesce(json_extract(data, '$.album'), '')), album_id, disc, track);".to_string(),
    // Files kept for offline playback. Paths are relative to the downloads folder.
    "CREATE TABLE download (
        song_id TEXT PRIMARY KEY,
        path TEXT NOT NULL,
        size INTEGER NOT NULL,
        added_at INTEGER NOT NULL
    ) WITHOUT ROWID;".to_string(),
    // What each download was made as. Null means the original file.
    "ALTER TABLE download ADD COLUMN quality_format TEXT;
    ALTER TABLE download ADD COLUMN quality_kbps INTEGER;".to_string(),
    // This account's plays inside the Top Songs window, from the server's scrobble history.
    "CREATE TABLE recent_play (
        id INTEGER PRIMARY KEY,
        song_id TEXT NOT NULL,
        played_at INTEGER NOT NULL
    );
    CREATE INDEX idx_recent_play_time ON recent_play(played_at);".to_string(),
    // Library artists the server calls similar, kept for the local day they were asked on.
    "CREATE TABLE similar_artist (
        artist_id TEXT PRIMARY KEY,
        day INTEGER NOT NULL,
        similar TEXT NOT NULL
    ) WITHOUT ROWID;".to_string(),
    // Albums keep their disc titles: forget the last scan so the next sync reads them again.
    "DELETE FROM meta WHERE key = 'last_scan_marker';".to_string(),
    // Playlists and albums kept on the device, each with its songs as of its last sync.
    "CREATE TABLE synced_collection (
        kind TEXT NOT NULL,
        id TEXT NOT NULL,
        since_ms INTEGER NOT NULL,
        complete INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (kind, id)
    ) WITHOUT ROWID;
    CREATE TABLE collection_song (
        kind TEXT NOT NULL,
        id TEXT NOT NULL,
        song_id TEXT NOT NULL,
        PRIMARY KEY (kind, id, song_id),
        FOREIGN KEY (kind, id) REFERENCES synced_collection(kind, id) ON DELETE CASCADE
    ) WITHOUT ROWID;
    CREATE INDEX idx_collection_song_song ON collection_song(song_id);
    ALTER TABLE download ADD COLUMN single INTEGER NOT NULL DEFAULT 1;".to_string(),
    // The Autoplay play log, plus running counts per song and artist. `ended` stays null when
    // the app quit mid-song.
    "CREATE TABLE play_event (
        id INTEGER PRIMARY KEY,
        song_id TEXT NOT NULL,
        artist_id TEXT,
        session INTEGER NOT NULL,
        started_ms INTEGER NOT NULL,
        ended_ms INTEGER,
        heard_ms INTEGER,
        duration_ms INTEGER,
        ended TEXT,
        origin TEXT NOT NULL,
        mode TEXT
    );
    CREATE INDEX idx_play_event_session ON play_event(session, started_ms);
    CREATE INDEX idx_play_event_song ON play_event(song_id);
    CREATE TABLE song_stat (
        song_id TEXT PRIMARY KEY,
        completions INTEGER NOT NULL DEFAULT 0,
        early_skips INTEGER NOT NULL DEFAULT 0,
        late_skips INTEGER NOT NULL DEFAULT 0,
        last_completed_ms INTEGER,
        last_early_skip_ms INTEGER
    ) WITHOUT ROWID;
    CREATE TABLE artist_stat (
        artist_id TEXT PRIMARY KEY,
        completions INTEGER NOT NULL DEFAULT 0,
        early_skips INTEGER NOT NULL DEFAULT 0,
        late_skips INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;".to_string(),
    // Cached Deezer answers for Autoplay and Artist Radio, evicted least recently used first.
    "CREATE TABLE deezer_cache (
        key TEXT PRIMARY KEY,
        fetched_ms INTEGER NOT NULL,
        used_ms INTEGER NOT NULL,
        value TEXT NOT NULL
    ) WITHOUT ROWID;
    CREATE INDEX idx_deezer_cache_used ON deezer_cache(used_ms);".to_string(),
    // Smart transitions: each played song's measured start and end (`audio::edges`), as JSON,
    // with the analysis version and the file size it was measured from.
    "CREATE TABLE song_edges (
        song_id TEXT PRIMARY KEY,
        version INTEGER NOT NULL,
        size INTEGER,
        data TEXT NOT NULL
    ) WITHOUT ROWID;".to_string(),
    // an artist's top song ids as the server answered them, kept for the local day they were asked on.
    "CREATE TABLE top_songs (
        artist_id TEXT PRIMARY KEY,
        day INTEGER NOT NULL,
        ids TEXT NOT NULL
    ) WITHOUT ROWID;".to_string(),
    "CREATE TABLE song_isrc (isrc TEXT NOT NULL, song INTEGER NOT NULL, PRIMARY KEY (isrc, song)) WITHOUT ROWID;
    CREATE INDEX idx_song_isrc_song ON song_isrc(song);
    INSERT OR IGNORE INTO song_isrc(isrc, song) SELECT upper(trim(j.value)), s.rowid FROM song s, json_each(s.data, '$.isrc') j WHERE trim(j.value) <> '';
    CREATE TRIGGER song_isrc_insert AFTER INSERT ON song BEGIN
        INSERT OR IGNORE INTO song_isrc(isrc, song) SELECT upper(trim(j.value)), new.rowid FROM json_each(new.data, '$.isrc') j WHERE trim(j.value) <> '';
    END;
    CREATE TRIGGER song_isrc_update AFTER UPDATE OF data ON song BEGIN
        DELETE FROM song_isrc WHERE song = old.rowid;
        INSERT OR IGNORE INTO song_isrc(isrc, song) SELECT upper(trim(j.value)), new.rowid FROM json_each(new.data, '$.isrc') j WHERE trim(j.value) <> '';
    END;
    CREATE TRIGGER song_isrc_delete AFTER DELETE ON song BEGIN
        DELETE FROM song_isrc WHERE song = old.rowid;
    END;".to_string(),
    "CREATE TABLE playlist_source (
        playlist_id TEXT PRIMARY KEY,
        service TEXT NOT NULL,
        source_id TEXT NOT NULL,
        name TEXT NOT NULL DEFAULT '',
        owner_name TEXT NOT NULL DEFAULT '',
        owner_picture TEXT,
        profile_id TEXT,
        sync INTEGER NOT NULL DEFAULT 0,
        updated_ms INTEGER NOT NULL DEFAULT 0
    ) WITHOUT ROWID;
    CREATE TABLE playlist_source_track (
        playlist_id TEXT NOT NULL,
        track_id TEXT NOT NULL,
        PRIMARY KEY (playlist_id, track_id)
    ) WITHOUT ROWID;".to_string(),
    "ALTER TABLE playlist_source ADD COLUMN two_way INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE playlist_source ADD COLUMN reviewed INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE playlist_sync_base (
        playlist_id TEXT NOT NULL,
        position INTEGER NOT NULL,
        remote_id TEXT,
        song_id TEXT,
        title TEXT NOT NULL DEFAULT '',
        artists TEXT NOT NULL DEFAULT '',
        album TEXT NOT NULL DEFAULT '',
        duration_ms INTEGER,
        isrc TEXT,
        hidden INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY (playlist_id, position)
    ) WITHOUT ROWID;".to_string(),
    "ALTER TABLE playlist_source DROP COLUMN reviewed;
    ALTER TABLE playlist_source ADD COLUMN source_revision INTEGER;
    CREATE TABLE liked_sync_base (
        remote_id TEXT,
        song_id TEXT
    );
    CREATE INDEX liked_sync_base_remote ON liked_sync_base(remote_id);
    UPDATE playlist_source SET sync = 0, two_way = 0 WHERE source_id = 'liked';".to_string(),
    "CREATE TABLE not_recommended (
        kind TEXT NOT NULL,
        id TEXT NOT NULL,
        name TEXT NOT NULL DEFAULT '',
        artist TEXT NOT NULL DEFAULT '',
        version TEXT NOT NULL DEFAULT '',
        added_at INTEGER NOT NULL,
        PRIMARY KEY (kind, id)
    ) WITHOUT ROWID;".to_string(),
    // which source a kept top songs answer is for, so a changed setting asks again.
    "ALTER TABLE top_songs ADD COLUMN source TEXT NOT NULL DEFAULT 'server';".to_string(),
    // favorites taken off while Liked Songs is two-way: only these unlike on Spotify. they are
    // recorded where the cause is known (extras.rs), so a sync's own updates never count.
    "CREATE TABLE liked_unstarred (song_id TEXT PRIMARY KEY) WITHOUT ROWID;
    CREATE TRIGGER liked_unstarred_drop AFTER UPDATE OF starred ON song
        WHEN OLD.starred IS NULL AND NEW.starred IS NOT NULL
        BEGIN DELETE FROM liked_unstarred WHERE song_id = NEW.id; END;".to_string(),
    "DROP TRIGGER IF EXISTS liked_unstarred_add;".to_string()]
}

/// Apply any migrations that haven't run. Each runs in its own transaction with its version
/// bump, so an interrupted upgrade leaves a clean earlier version.
pub fn migrate(conn: &mut Connection) -> Result<()> {
    let applied: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (i, sql) in migrations().iter().enumerate().skip(applied as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn current_version() -> usize {
    migrations().len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_16(path: &std::path::Path, with_dev_revision: bool) {
        let mut conn = Connection::open(path).unwrap();
        for (i, sql) in migrations().iter().take(16).enumerate() {
            let tx = conn.transaction().unwrap();
            tx.execute_batch(sql).unwrap();
            tx.pragma_update(None, "user_version", (i + 1) as i64).unwrap();
            tx.commit().unwrap();
        }
        if with_dev_revision {
            conn.execute_batch("ALTER TABLE playlist_source ADD COLUMN revision TEXT").unwrap();
        }
        conn.execute_batch(
            "INSERT INTO playlist (id, name, sort_name, data) VALUES ('p1', 'Road', 'road', '{}');
             INSERT INTO playlist_source (playlist_id, service, source_id, name, sync, two_way, reviewed) VALUES ('p1', 'spotify', 'abc', 'Road', 1, 1, 1);
             INSERT INTO playlist_source (playlist_id, service, source_id, name, sync) VALUES ('p2', 'spotify', 'liked', 'Liked', 1);
             INSERT INTO playlist_sync_base (playlist_id, position, remote_id, song_id) VALUES ('p1', 0, 'r1', 's1');",
        )
        .unwrap();
        if with_dev_revision {
            conn.execute_batch("UPDATE playlist_source SET revision = 'AAAAAw' WHERE playlist_id = 'p1'").unwrap();
        }
    }

    #[test]
    fn a_v16_library_with_imports_upgrades_and_opens() {
        for dev in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("l.sqlite");
            at_16(&path, dev);
            let db = crate::library::Library::open(&crate::library::LibraryConfig { path: path.clone() }).unwrap();
            drop(db);
            let conn = Connection::open(&path).unwrap();
            let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
            assert_eq!(version as usize, current_version());
            let row: (String, bool, bool, Option<i64>) = conn.query_row("SELECT source_id, sync, two_way, source_revision FROM playlist_source WHERE playlist_id = 'p1'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
            assert_eq!(row, ("abc".into(), true, true, None));
            let liked: (bool, bool) = conn.query_row("SELECT sync, two_way FROM playlist_source WHERE playlist_id = 'p2'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            assert_eq!(liked, (false, false), "an old Liked Songs import is a plain playlist now");
            assert!(conn.prepare("SELECT reviewed FROM playlist_source").is_err(), "reviewed is gone");
            let base: i64 = conn.query_row("SELECT count(*) FROM playlist_sync_base", [], |r| r.get(0)).unwrap();
            assert_eq!(base, 1);
        }
    }
}
