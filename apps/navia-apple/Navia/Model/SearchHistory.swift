import Foundation
import NaviaCoreFFI

nonisolated enum RecentItem: Identifiable, Equatable, Sendable {
    case artist(ArtistRow)
    case album(AlbumRow)
    case song(SongRow)
    case playlist(PlaylistRow)
    case genre(GenreEntry)

    var kind: SearchOpenedKind {
        switch self {
        case .artist: .artist
        case .album: .album
        case .song: .song
        case .playlist: .playlist
        case .genre: .genre
        }
    }

    var key: String {
        switch self {
        case .artist(let a): a.id
        case .album(let a): a.id
        case .song(let s): s.id
        case .playlist(let p): p.id
        case .genre(let g): g.name
        }
    }

    var id: String { "\(kind)-\(key)" }

    var name: String {
        switch self {
        case .artist(let a): a.name
        case .album(let a): a.name
        case .song(let s): s.title
        case .playlist(let p): p.name
        case .genre(let g): g.name
        }
    }

    /// "Song • A, B", the kind plain and each artist a link.
    @MainActor var line: [LinkPiece] {
        let (kind, detail): (String, [LinkPiece]) = switch self {
        case .artist: (L("Artist"), [])
        case .album(let a): (L("Album"), LinkPiece.artist(a))
        case .song(let s): (L("Song"), LinkPiece.artist(s))
        case .playlist(let p): (L("Playlist"), LinkPiece.plain(Ln("{count} song", "{count} songs", p.songCount)))
        case .genre: (L("Genre"), [])
        }
        return LinkPiece.joined([LinkPiece.plain(kind), detail], separator: " • ")
    }

    var artworkURL: URL? {
        switch self {
        case .artist(let a): a.photoURL
        case .album(let a): a.artworkURL
        case .song(let s): s.artworkURL
        case .playlist(let p): p.coverURL ?? p.collage.first
        case .genre(let g): g.covers.first
        }
    }
}

nonisolated struct SearchHistory: Equatable, Sendable {
    var queries: [String] = []
    var opened: [RecentItem] = []
    var isEmpty: Bool { queries.isEmpty && opened.isEmpty }
}
