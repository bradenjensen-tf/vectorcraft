# .ai Save Size Investigation

> **Status:** Investigation proposal  
> **Created:** 2026-11-20  
> **Related:** PR B - .ai save size bloat

## Problem Statement

`.ai` files are reported to be 3-15x the size of their source documents. This is caused by embedding two full editing copies of the document:

1. **VectorCraft native document** - for VectorCraft to reopen the document with full fidelity
2. **AIPrivateData** - for Adobe Illustrator to open the document with editability

Both copies are compressed (zstd level 16; level 9 before 2026-12-22) but still represent substantial data duplication. See **Measured 2026-12-22** at the end for what the bytes actually are.

## Current Implementation

A PDF-compatible `.ai` file contains:
1. PDF page content (visible art, potentially rasterized/flattened)
2. VectorCraft native document (embedded in PDF, compressed)
3. AIPrivateData (Illustrator-format editing data, compressed)

See:
- `crates/engine/src/cmd/fileio/save.rs` lines 840-868 (native and private closures)
- `crates/eps/src/ai_editing.rs` (AIPrivateData generation)
- `crates/pdf/src/piece_info.rs` (AIPrivateData embedding)

## Why Both Copies Exist

| Copy | Purpose | Compression |
|------|---------|-------------|
| VectorCraft native | Full VectorCraft editability (effects, symbols, swatches, styles) | zstd level 16 (level 9 before 2026-12-22) via format |
| AIPrivateData | Illustrator compatibility (layers, paths, colors, artboards) | zstd level 16 (level 9 before 2026-12-22) |

Both serve different apps and have different capabilities:
- VectorCraft native preserves features Illustrator doesn't understand
- AIPrivateData writes in a format Illustrator can read

## Investigation Questions

1. **User intent analysis**: Do users save `.ai` primarily for:
   - Illustrator compatibility (needs AIPrivateData)
   - VectorCraft editing preservation (needs native)
   - Both (needs both)

2. **Size breakdown**: What percentage of file size comes from:
   - PDF page content
   - VectorCraft native copy
   - AIPrivateData copy
   - Shared resources (images embedded multiple times)

3. **Deduplication opportunities**:
   - Can images be shared between copies?
   - Can text/path data be deduplicated?
   - Is there redundant metadata?

4. **User options**: Should there be explicit options like:
   - `editingData: false` (already exists - disables AIPrivateData)
   - New option to disable VectorCraft native while keeping AIPrivateData?

## Risks of Changing

- **Data loss**: Removing either copy means losing editability in one app
- **Compatibility**: AIPrivateData format is reverse-engineered from user files
- **Round-trip fidelity**: Changes could affect open/save/open cycles

## Proposed Next Steps

1. **Measure**: Profile file sizes on representative documents to understand the breakdown
2. **Document**: Add size expectations to user-facing documentation
3. **Consider**: User-facing option to choose "VectorCraft only" or "Illustrator compatible"
4. **Investigate**: Image deduplication between the three representations

## Implementation Priority

**Low** - The current approach is correct for maximum compatibility. File size is a tradeoff for editability. Any changes risk breaking round-trip fidelity.

The existing `editingData: false` option already allows users to reduce size when they don't need Illustrator compatibility.

## Measured 2026-12-22

Six customer packaging masters (3.3-6.0 MB PDF-compatible `.ai` files from Illustrator, with no
AIPrivateData of their own), saved as `.ai` by VectorCraft at fork/main 9ff10fb068, then split per
stream with pikepdf (both editing copies decompressed and measured too):

- The two editing copies are 69-94% of every file; each one alone is about the size of the whole
  source, or several times it. The PDF part is 2.8-4.5 MB, near the source size.
- Images are not the cause: they compress to under 1.5 MB per copy in every file (AIPrivateData
  stores rasters raw before zstd, 15-84 MB of them, which zstd shrinks 50-100x).
- Path points are the cause: 385k-1.56M anchors per document, about 70 bytes each in the native
  JSON and about 100 in the AIPrivateData PostScript before compression, 8-19 bytes each after.
- Four masters draw one form XObject (a full copy of the art, used by the prepress tool for mirrored
  bleed strips) 3-9 times. The PDF interpreter inlines forms, so the document holds each use as
  separate paths with the matrix applied: 1.56M anchors where the source has 311k unique. 45-88% of
  the anchors lie entirely outside their clipping path (the PDF part, written with culling, holds
  about the visible remainder: 184k anchors for the pouch).
- Level 16 instead of level 9 writes the same decoded bytes 19-23% smaller, so files are 15-19%
  smaller, at 2-3x the save time.

Not done (they change editability or need a product decision), estimated for the pouch
(49.5 MB after level 16): dropping either copy -23 MB; removing art outside its clip ~-44 MB;
importing a reused form as one symbol with instances ~-40 MB (the last two overlap).
