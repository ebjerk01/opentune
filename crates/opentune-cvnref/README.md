# opentune-cvnref

Community **CALID → known-stock CVN** reference for
[OpenTune](https://github.com/ebjerk01/opentune).

OpenTune reads a calibration ID (**CALID**) and calibration verification number
(**CVN**) over OBD mode 09 (infotypes `04` and `06`). A CVN is a checksum over
the calibration, so **a CVN that differs from the stock value for its CALID
means the calibration was modified**. Stating that principle is free; making the
call needs a reference of which CVNs are stock for a given CALID. That is what
this crate provides — the *mechanism*, not a fabricated list.

## Three-state, honest verdict

```rust
use opentune_cvnref::{verdict, Verdict};

match verdict(calid, cvn) {
    Verdict::Stock                       => "matches a known-stock CVN",
    Verdict::Modified { known_stock }    => "differs from stock -> modified",
    Verdict::Unknown                     => "no reference for this CALID",
};
```

The middle state is deliberate. If a CALID is not in the reference, the answer
is **`Unknown`** — never "stock". OpenTune does not guess a car clean.

## Data format & honesty contract

`data/stock-cvn.tsv` is tab-separated, one entry per line:

```
CALID <TAB> CVN <TAB> PROVENANCE
```

- **CALID** — exactly as read over mode 09 infotype `04`.
- **CVN** — a *known-stock* CVN for that CALID, 8 hex digits as read over
  infotype `06` (case / spacing normalised, `0x` prefix optional). A CALID may
  have several stock CVNs; add one line each.
- **PROVENANCE** — where the pair was verified (free text). Never add a line you
  cannot vouch for.

Lines starting with `#` and blank lines are ignored.

This is **community / user data**, exactly like the VCDS label files. The
bundled table ships **empty of real-vehicle data**. Its only seeded entries are
the two OpenTune offline-simulator fixtures (`OT-DEMO-CAL-0001`,
`OT-DEMO-DPF-0001`), clearly marked in the data file as **not** claims about any
real vehicle; they exist so the stock-vs-modified path has something to resolve
in tests and the `--driver obdsim` demo.

**Never invent a "stock" CVN.** A fabricated stock value would make a modified
calibration read clean — the exact failure this crate exists to prevent. Absent
a verified pair, the honest answer is `Unknown`.

## Populating it

Add your own verified stock reads (record the car / source in PROVENANCE), or
community submissions whose provenance you trust, to `data/stock-cvn.tsv`. The
table is embedded at compile time, so additions ship inside the binary.

For ad-hoc, no-rebuild use, [`Reference`] loads the same TSV schema at runtime
(e.g. the CLI's `obd info --cvn-ref <file>`), optionally on top of the bundled
table ([`Reference::with_builtin`]).

## API

- `verdict(calid, cvn) -> Verdict` — three-state answer against the bundled table.
- `stock_cvns(calid) -> Vec<&str>` — recorded stock CVNs for a CALID.
- `normalize_cvn(cvn) -> String` — canonical CVN form for comparison.
- `parse_tsv(text) -> Vec<StockEntry>` / `builtin() -> &[StockEntry]`.
- `Reference` — a runtime-extensible table with the same resolution.

The crate has **no dependencies beyond `std`** and can be built and tested on
its own:

```sh
cargo test -p opentune-cvnref
```

## Licence

GPL-3.0-or-later, same as the rest of OpenTune.
