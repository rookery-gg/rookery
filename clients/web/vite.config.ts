import { defineConfig, loadEnv } from "vite";
import react from "@vitejs/plugin-react";

// Im Entwicklungsbetrieb liegt alles hinter einem Ursprung, auch die
// API und das Gateway. Das ist nicht Bequemlichkeit: der Server schickt
// keine CORS-Koepfe, und solange er das nicht tut, ist ein Proxy die
// einzige Variante, die auch im Betrieb so aussieht -- dort steht ein
// Webserver vor beidem.
//
// Wohin, sagt `.env.local` oder die Umgebung (siehe `.env.example`):
//   ROOKERY_API_ZIEL      Vorgabe http://127.0.0.1:8080
//   ROOKERY_GATEWAY_ZIEL  Vorgabe http://127.0.0.1:8081
//
// Gelesen wird mit `loadEnv` und leerem Vorsatz, damit die Namen ohne
// `VITE_` auskommen: diese Werte gehen in den Proxy und nie in das
// Bundle, also haben sie im Client nichts zu suchen.
export default defineConfig(({ mode }) => {
  const env = { ...loadEnv(mode, process.cwd(), ""), ...process.env };
  const api = env.ROOKERY_API_ZIEL ?? "http://127.0.0.1:8080";
  const gateway = env.ROOKERY_GATEWAY_ZIEL ?? "http://127.0.0.1:8081";

  return {
    plugins: [react()],
    server: {
      port: 5173,
      proxy: {
        "/api": { target: api, changeOrigin: true },
        // Der Socket liegt auf `/`; der Vorsatz ist nur dazu da, ihn
        // vom Rest unterscheidbar zu machen.
        "/gateway": {
          target: gateway,
          ws: true,
          changeOrigin: true,
          rewrite: (weg: string) => weg.replace(/^\/gateway/, "/"),
        },
      },
    },
  };
});
