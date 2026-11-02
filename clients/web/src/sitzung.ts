// Die eine Sitzung dieser Anwendung, und der Haken, mit dem React sie
// liest.
//
// Das Token liegt in `localStorage`. Das ist eine Abwaegung und keine
// Entscheidung fuer immer: so uebersteht die Anmeldung ein Neuladen,
// aber ein eingeschleustes Skript koennte es lesen. Die richtige
// Antwort ist ein Cookie mit `HttpOnly` und `SameSite` -- die braucht
// aber einen Endpunkt, der eines setzt, und den gibt es noch nicht.

import { Sitzung, type SpeicherZustand } from "@rookery/client-core";
import { useStore } from "zustand";

export const sitzung = new Sitzung({
  ablage: {
    lesen: (k) => {
      try {
        return globalThis.localStorage.getItem(k);
      } catch {
        // Privates Fenster, blockierte Speicher: dann gilt die
        // Anmeldung nur fuer diesen Besuch. Kein Grund abzubrechen.
        return null;
      }
    },
    schreiben: (k, w) => {
      try {
        globalThis.localStorage.setItem(k, w);
      } catch {
        /* siehe oben */
      }
    },
    loeschen: (k) => {
      try {
        globalThis.localStorage.removeItem(k);
      } catch {
        /* siehe oben */
      }
    },
  },
});

/** Liest einen Ausschnitt des Zustands und zeichnet bei Aenderung neu. */
export function useSpeicher<T>(wahl: (zustand: SpeicherZustand) => T): T {
  return useStore(sitzung.speicher, wahl);
}
