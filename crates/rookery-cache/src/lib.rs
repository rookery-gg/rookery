//! Die Redis-Fassungen der Gateway-Ablagen.
//!
//! Warum ein eigenes Crate und nicht `rookery-store`: dort liegen SQL und
//! Migrationen, und die `redis`-Abhaengigkeit hat dort nichts zu suchen.
//! Die Trennung folgt derselben Linie wie im Rest des Baums — das Trait
//! steht beim Dienst, der es braucht, der Adapter daneben.
//!
//! Was hier liegt, ist bewusst fluechtig. Nichts davon ist Quelle der
//! Wahrheit: der Resume-Puffer ueberbrueckt Sekunden, und geht er
//! verloren, meldet sich der Client neu an und laedt ueber die REST-API
//! nach. Alles, was einen Neustart ueberleben muss, gehoert nach
//! PostgreSQL.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod resume;

pub use resume::RedisResumeBuffer;
