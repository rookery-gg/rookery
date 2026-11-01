//! Die Drahtdarstellung von Rookery, erzeugt aus `proto/rookery/v1/*.proto`.
//!
//! Der Code unter `src/gen/` ist generiert und **eingecheckt**. Das kostet
//! Platz im Diff, nimmt dem Build aber jede Abhaengigkeit von `protoc`, von
//! `buf` und von Netzzugang: `cargo build` funktioniert in einem leeren
//! Container ohne Vorbereitung. Dass die eingecheckte Fassung zum Schema
//! passt, prueft die CI, indem sie neu erzeugt und auf Unterschiede sieht.
//!
//! Erzeugen:
//!
//! ```text
//! buf generate
//! ```

#![forbid(unsafe_code)]

/// Version 1 des Protokolls. Die Enum-Werte sind Drahtkodierung und aendern
/// sich nie.
pub mod v1 {
    // Generierter Code haelt sich nicht an alle Stilregeln dieses Workspace.
    #![allow(clippy::all, clippy::pedantic, missing_docs)]

    include!("gen/rookery.v1.rs");
}
