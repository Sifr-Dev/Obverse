# Provisional name: Obverse

**Status:** provisional. Do not treat it as cleared for trademark or as a
crates.io reservation.

## Why the name

"Obverse" is the face of a coin that carries the principal design, and by
extension the side of anything that is presented to view. The tool observes the
side of a build that is normally hidden: what a build script actually touched
versus what it declared. That is the intended metaphor.

## Risk assessment: medium

* **Search adjacency.** "Obverse" is a common English word and a numismatics
  term. Searching for it returns coins, dictionaries, design studios and small
  software projects before it returns this tool. Discoverability is therefore
  weak, and a future search for "obverse cargo build script" is doing most of
  the work.
* **Trademark adjacency.** A casual check has not found a software trademark
  registration that would obviously block a developer tool, but **no formal
  trademark clearance has been performed**. "Obverse" is used as a mark by
  businesses in unrelated classes (design, publishing, collectibles). A
  registration in a software class would change the assessment.
* **Package registries.** The name has not been reserved on crates.io. A
  similarly named crate may exist; `cargo search` and `cargo add` were not run
  as part of this build. Publishing under the name is blocked until that is
  checked.
* **Repository namespace.** The public repository is created as
  `Sifr-Dev/Obverse` only when the vertical slice exists. The GitHub owner is
  the project organisation, so the URL is stable even if the crate name changes.

## Consequences for this milestone

* The README, crate metadata and repository description all say "provisional".
* Nothing claims exclusivity, and there is no logo or wordmark asset.
* The crate name in `Cargo.toml` is `obverse` for build purposes only; renaming
  later means changing the package name, the binary name, the report `tool`
  field (which is versioned by schema) and documentation.

## Recommended next step

Before public announcement: run a crates.io name check, a USPTO/EUIPO software
class search, and a general web search for "Obverse" + "developer tool". If any
result is close, rename before the first release; the schema fields
(`obverse.report/1`, `obverse.check/1`, `obverse.verify/1`) are the only
persisted strings that would need a deliberate migration decision.
