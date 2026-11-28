import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import Styleguide from "./Styleguide";
import "./tokens.css";
import "./styles.css";

const isStyleguide =
  window.location.pathname === "/styleguide" || window.location.hash === "#/styleguide";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>{isStyleguide ? <Styleguide /> : <App />}</React.StrictMode>
);
