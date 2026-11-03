//! Hochgeladene Dateien: pruefen, ablegen, wiederfinden.
//!
//! Zugeschnitten wie `rookery_chat`: ein Dienst ([`Files`]) ueber einer
//! Speicherschnittstelle ([`store`]), dazu ein Modell mit den Pruefungen
//! ([`model`]). Wo die Bytes liegen und warum, steht im Kommentar von
//! [`store`] — das ist die Entscheidung dieser Kiste.
//!
//! Was hier **nicht** steht:
//!
//! - **Die Hochlade-Routen.** Diese Kiste nimmt `Vec<u8>` und einen Zweck;
//!   in welcher Form sie ueber die Leitung kommen und wer sie hochladen
//!   darf, entscheidet die REST-API — fuer Logo und Banner eines Servers
//!   heute als roher Anfragekoerper, mit der Begruendung an den Routen.
//! - **Verweise.** Dass ein Server dieses Logo hat, steht in seiner Zeile
//!   und nicht hier. Diese Kiste kennt nur Bytes unter einem Hash — darum
//!   kennt sie auch keine Snowflakes und keine Mitgliedschaft.
//! - **Wer eine private Datei lesen darf.** [`sign`] rechnet eine Signatur
//!   und prueft sie; dass vor dem Ausgeben einer signierten Adresse ein
//!   Recht geprueft wird, ist Sache des Aufrufers. Diese Kiste kennt keine
//!   Nutzer, und eine halbe Rechtepruefung hier waere schlechter als
//!   keine.
//! - **Bildbearbeitung.** Keine Groessenaenderung, keine Vorschaubilder,
//!   kein Umkodieren. Das verlangt einen Dekoder im Annahmepfad, und der
//!   waere die groesste Angriffsflaeche des ganzen Uploads; bis dahin
//!   liefert der Server die Datei aus, wie sie hochgeladen wurde.
//! - **Aufraeumen.** Unreferenzierte Bytes bleiben liegen; der Grund steht
//!   bei [`store`].
//!
//! Mehr als ein Knoten geht, weil der Speicher hinter dem Trait PostgreSQL
//! ist und nicht die Platte eines Knotens.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod model;
pub mod sign;
pub mod store;

mod service;

pub use model::{sniff, FileKey, FileKind, FilePurpose, StoredFile};
pub use service::Files;
pub use sign::{SignatureError, UrlSigner};
pub use store::{FileStore, MemoryFileStore};
