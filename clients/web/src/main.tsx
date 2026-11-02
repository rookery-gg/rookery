import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "./app";
import "./stil.css";

const wurzel = document.getElementById("wurzel");
if (wurzel === null) throw new Error("#wurzel fehlt in index.html");

createRoot(wurzel).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
