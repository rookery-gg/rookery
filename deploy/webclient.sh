#!/usr/bin/env bash
#
# Liefert den Web-Client in einen Proxmox-LXC aus.
#
# Der Bau laeuft hier, nicht dort: der Container braucht dann weder Node
# noch pnpm noch das Netz zur Registry, und was ausgeliefert wird, ist
# genau das, was `pnpm build` aus dem aktuellen Arbeitsbaum erzeugt hat.
#
# Wiederholbar: ein zweiter Lauf tauscht die Dateien und laedt nginx neu,
# ohne etwas anderes anzufassen.
#
# Was hier NICHT passiert, und warum:
#   * Kein TLS. Davor steht der Nginx Proxy Manager, der das Zertifikat
#     haelt und auf diesen Container auf Port 80 zeigt. Zwei Stellen mit
#     Zertifikaten waeren eine zu viel.
#   * Kein Bau des Servers. rookery-server auf dem API-Container ist ein
#     eigener Schritt; dieses Skript faesst ihn nicht an.
#   * Kein Eintrag im Proxy. Den legt man einmal an, nicht bei jeder
#     Auslieferung.
#
# Aufruf:
#   deploy/webclient.sh                      # Vorgaben, siehe unten
#   CTID=27083 NODE=root@192.168.27.10 deploy/webclient.sh
#
# Vorgaben passen auf den Bestand: Container 27083 (rookery.crat.ch),
# API und Gateway auf 27084.

set -euo pipefail

CTID="${CTID:-27083}"
NODE="${NODE:-root@192.168.27.10}"
API="${API:-192.168.27.84:8080}"
GATEWAY="${GATEWAY:-192.168.27.84:8081}"
ZIEL="${ZIEL:-/var/www/rookery}"

wurzel="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$wurzel"

sagen() { printf '\033[1m==>\033[0m %s\n' "$*"; }

# ── Bauen ───────────────────────────────────────────────────────────────
sagen "Web-Client bauen"
pnpm install --frozen-lockfile
pnpm build

dist="clients/web/dist"
[[ -f "$dist/index.html" ]] || { echo "kein $dist/index.html -- hat der Bau etwas erzeugt?" >&2; exit 1; }

# ── Packen ──────────────────────────────────────────────────────────────
# Zwei Schalter gegen zwei verschiedene Eigenheiten von macOS:
# COPYFILE_DISABLE verhindert die `._name`-Dateien, die sonst neben jeder
# Datei im Webverzeichnis landen, und --no-xattrs die erweiterten
# Attribute im Archiv, ueber die das tar auf der Gegenseite bei jeder
# Datei eine Warnung schreibt. Beide sind harmlos und beide verdecken,
# was sonst in der Ausgabe stuende.
beutel="$(mktemp -t rookery-web)".tgz
trap 'rm -f "$beutel"' EXIT
COPYFILE_DISABLE=1 tar --no-xattrs -czf "$beutel" -C "$dist" .
sagen "gepackt: $(du -h "$beutel" | cut -f1)"

# Die Konfiguration mit den echten Adressen fuellen.
konf="$(mktemp -t rookery-nginx)"
trap 'rm -f "$beutel" "$konf"' EXIT
sed -e "s|@API@|$API|" -e "s|@GATEWAY@|$GATEWAY|" \
    deploy/webclient.nginx.conf > "$konf"

# ── Hochladen ───────────────────────────────────────────────────────────
sagen "zu $NODE, Container $CTID"
scp -q "$beutel" "$NODE:/tmp/rookery-web.tgz"
scp -q "$konf"   "$NODE:/tmp/rookery-nginx.conf"

# ── Auslieferen ─────────────────────────────────────────────────────────
# shellcheck disable=SC2087  # Die Werte sollen hier expandieren, nicht dort.
ssh "$NODE" bash -s <<EOF
set -euo pipefail

# nginx nur installieren, wenn es fehlt -- apt-get ist bei jedem Lauf
# teuer und schreibt Protokolle.
if ! pct exec $CTID -- test -x /usr/sbin/nginx; then
  echo "==> nginx installieren"
  pct exec $CTID -- bash -c 'DEBIAN_FRONTEND=noninteractive apt-get update -qq \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq nginx' >/dev/null
fi

pct push $CTID /tmp/rookery-web.tgz   /tmp/rookery-web.tgz   --perms 644
pct push $CTID /tmp/rookery-nginx.conf /etc/nginx/sites-available/rookery --perms 644

pct exec $CTID -- bash -c '
  set -euo pipefail
  mkdir -p "$ZIEL"

  # Erst daneben auspacken, dann tauschen: waehrend des Auspackens darf
  # kein Besucher ein halbes Verzeichnis sehen, und ein Fehler beim
  # Entpacken laesst den alten Stand stehen.
  neu="\$(mktemp -d "${ZIEL}.neu.XXXX")"
  tar -xzf /tmp/rookery-web.tgz -C "\$neu"
  test -f "\$neu/index.html"
  chown -R www-data:www-data "\$neu"
  alt="\$(mktemp -d "${ZIEL}.alt.XXXX")"
  mv "$ZIEL" "\$alt/weg" 2>/dev/null || true
  mv "\$neu" "$ZIEL"
  rm -rf "\$alt"
  rm -f /tmp/rookery-web.tgz

  rm -f /etc/nginx/sites-enabled/default
  ln -sfn /etc/nginx/sites-available/rookery /etc/nginx/sites-enabled/rookery
  nginx -t
'

# reload und nicht "enable --now": laeuft nginx schon, tut --now nichts,
# und dann bedient es weiter die alte Konfiguration. Genau das ist beim
# ersten Mal von Hand passiert.
pct exec $CTID -- systemctl enable nginx >/dev/null 2>&1
if pct exec $CTID -- systemctl is-active --quiet nginx; then
  pct exec $CTID -- systemctl reload nginx
else
  pct exec $CTID -- systemctl start nginx
fi

rm -f /tmp/rookery-web.tgz /tmp/rookery-nginx.conf
EOF

# ── Nachsehen ───────────────────────────────────────────────────────────
# Vom Container aus, nicht von hier: so misst die Pruefung die
# Auslieferung und nicht den Weg durch Proxy und DNS.
sagen "nachsehen"
ssh "$NODE" "pct exec $CTID -- bash -c '
  f() { printf \"    %-26s %s\n\" \"\$1\" \"\$(curl -s -o /dev/null -w \"%{http_code}\" \"http://127.0.0.1\$2\")\"; }
  f \"Oberflaeche\"        /
  f \"unbekannter Pfad\"   /irgendwo
  f \"API (401 erwartet)\" /api/v1/users/@me
  printf \"    %-26s %s\n\" \"Gateway\" \"\$(curl -s -o /dev/null -w \"%{http_code}\" \
    -H \"Connection: Upgrade\" -H \"Upgrade: websocket\" \
    -H \"Sec-WebSocket-Version: 13\" -H \"Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\" \
    --max-time 5 \"http://127.0.0.1/gateway?v=1&encoding=proto\")\"
'"

sagen "fertig"
