// Anmelden und registrieren in einer Maske.
//
// Eine und nicht zwei: solange es keine Einladungen und keine
// E-Mail-Bestaetigung gibt, unterscheiden sich die beiden Wege nur in
// zwei Feldern, und zwei Masken waeren zweimal dieselbe Fehlerbehandlung.

import { istApiFehler } from "@rookery/client-core";
import { useState, type FormEvent } from "react";

import { sitzung } from "./sitzung";

export function Anmeldung() {
  const [neu, setNeu] = useState(false);
  const [kennung, setKennung] = useState("");
  const [anzeigename, setAnzeigename] = useState("");
  const [email, setEmail] = useState("");
  const [passwort, setPasswort] = useState("");
  const [fehler, setFehler] = useState<string | null>(null);
  const [laeuft, setLaeuft] = useState(false);

  async function abschicken(e: FormEvent) {
    e.preventDefault();
    setFehler(null);
    setLaeuft(true);
    try {
      if (neu) {
        await sitzung.rest.register({
          username: kennung,
          display_name: anzeigename.length > 0 ? anzeigename : kennung,
          email,
          password: passwort,
        });
      }
      await sitzung.anmelden(neu ? kennung : kennung, passwort);
    } catch (e) {
      // Der Text des Servers ist der bessere: er weiss, woran es lag.
      setFehler(istApiFehler(e) ? e.message : "Verbindung fehlgeschlagen");
    } finally {
      setLaeuft(false);
    }
  }

  return (
    <main className="tor">
      <form className="karte" onSubmit={abschicken}>
        <h1>Rookery</h1>
        <p className="leise">
          {neu ? "Konto anlegen" : "Mit Nutzername oder E-Mail anmelden"}
        </p>

        <label>
          {neu ? "Nutzername" : "Nutzername oder E-Mail"}
          <input
            autoComplete={neu ? "username" : "username"}
            value={kennung}
            onChange={(e) => setKennung(e.target.value)}
            required
          />
        </label>

        {neu ? (
          <>
            <label>
              Anzeigename
              <input
                value={anzeigename}
                onChange={(e) => setAnzeigename(e.target.value)}
                placeholder={kennung}
              />
            </label>
            <label>
              E-Mail
              <input
                type="email"
                autoComplete="email"
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                required
              />
            </label>
          </>
        ) : null}

        <label>
          Passwort
          <input
            type="password"
            autoComplete={neu ? "new-password" : "current-password"}
            value={passwort}
            onChange={(e) => setPasswort(e.target.value)}
            required
          />
        </label>

        {fehler !== null ? <p className="fehler">{fehler}</p> : null}

        <button type="submit" disabled={laeuft}>
          {laeuft ? "…" : neu ? "Konto anlegen" : "Anmelden"}
        </button>
        <button
          type="button"
          className="flach"
          onClick={() => {
            setNeu(!neu);
            setFehler(null);
          }}
        >
          {neu ? "Ich habe schon ein Konto" : "Neues Konto anlegen"}
        </button>
      </form>
    </main>
  );
}
