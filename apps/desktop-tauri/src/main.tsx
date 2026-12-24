import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { initErrorReporting } from "./lib/errorReporting";
import "./styles.css";
import "./surfaces/settings/settings-layout.css";
import "./surfaces/menu-surface-layout.css";
import "./surfaces/minimal-overview.css";
import "./surfaces/tray-card-dark.css";
import "./surfaces/tray-card-modern.css";
import "./surfaces/tray-card.css";

void initErrorReporting();

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
