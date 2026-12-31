import init from "./web.js";
init().catch((e) => {
  const n = document.getElementById("notice");
  n.hidden = false;
  n.textContent = "Questo browser non riesce ad avviare la pagina: " + e;
});
