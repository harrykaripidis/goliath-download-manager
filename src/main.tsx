import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/inter";
import "./styles/index.css";
import App from "./App";

const rootElement = document.getElementById("root");
if (!rootElement) {
  throw new Error("Goliath: #root element not found");
}

document.documentElement.dataset.theme = document.documentElement.dataset.theme || "dark";

createRoot(rootElement).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
