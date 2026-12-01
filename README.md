# ZstdChess

Rust CLI that samples chess data from `.zst` dumps, streaming and decompressing on the fly:

- **PGN games** (`.pgn.zst`): whole games by rating bracket, or positions by rating bracket × game phase.
- **Evaluated positions** (`.jsonl.zst`, Lichess evaluation database format): positions by game phase × |cp| range.

The kind is detected from the first source. Sources are read in order; reading stops once every group is full.

## Usage

```bash
./target/release/zstdchess.exe --config pgn_config.json
./target/release/zstdchess.exe --config eval_config.json
```

Output: one file per group in `output/<name>/` and `summary.txt`. Running again with the same `name` replaces them.

## PGN games

```json
{
  "zstd_database": ["db/lichess_db_standard_rated_2026-08.pgn.zst"],
  "name": "2026_rapid_256",
  "groups": {
    "events": ["Rated Rapid game"],
    "time_controls": ["600+0"],
    "min_plies": 5,
    "start": 600,
    "end": 2600,
    "interval": 200,
    "delta": 100,
    "size": 256,
    "phases": ["opening", "middlegame", "endgame"]
  },
  "player": { "quota": 3, "banned_string": ["BOT"], "required_string": [] }
}
```

- `zstd_database`: local paths or HTTP(S) URLs.
- `events`, `time_controls`: accepted header values; empty = any.
- `min_plies`: minimum half-moves.
- `start`, `end`, `interval`: rating brackets; `end` and above go to the `plus` bracket.
- `delta`: maximum rating difference between the players.
- `size`: items per group; `0` = unlimited.
- `phases` (optional): without it, games go to `bracket_*.pgn`; with it, positions go to `bracket_*_<phase>.jsonl.zst`, at most one per phase per game (first 8 plies skipped, no repeated positions).
- `window` (optional, positions mode): half-moves of history saved with each position; `0` = none.
- `min_clock` (optional, positions mode): skip positions where the side to move has less than this many seconds on
  the clock, and games without `[%clk]`; `0` = no filter.
- `quota`: maximum games per player; `0` = unlimited.
- `banned_string` / `required_string`: excluded / required titles.

A game goes to the higher-rated player's bracket, or to the lower-rated player's when the first is full or out of range.

Position line: `{"fen", "move" (played), "ply", "result", "white_elo", "black_elo", "hash"}`, plus, when available:

- `window_fen`, `window_moves`: the position `window` half-moves earlier and the UCI moves from it to this one
  (replaying them gives `fen`);
- `clock`, `clock_after`: clock of the side to move before and after the move, in seconds (`[%clk]`; before a
  side's first move, the TimeControl base). Lichess dumps record whole seconds;
- `eval`: `[%eval]` of this position (annotated after the previous move), White's cp, capped at ±4000, mate = ±4000.
  Only analysed games have it (about 7.5% of 180+0 positions in a 2026-10 sample).

`hash` is the Zobrist key of the position (pieces, side to move, castling, en passant) in hex, the same key used to
skip repeated positions.

## Evaluated positions

```json
{
  "zstd_database": ["db/lichess_db_eval.jsonl.zst"],
  "name": "eval_phases",
  "groups": {
    "phases": ["opening", "middlegame", "endgame"],
    "cp": [50, 150, 300, 600, 1500],
    "size": 100000
  },
  "position": { "min_depth": 20 }
}
```

- `cp`: |cp| range limits; `[50, 150]` gives `0_49`, `50_149`, `150_plus`.
- `min_depth`: the deepest evaluation is used, skipped if shallower.

Files: `<phase>_<range>.jsonl.zst`. Line: `{"fen", "move" (best), "cp", "mate", "depth"}`, from White's point of view; cp capped at ±4000, mate = ±4000.

## Game phase

Lichess `Divider`: middlegame at ≤ 10 major/minor pieces, a back rank with < 4 pieces, or enough mixing; endgame at ≤ 6 major/minor pieces.
