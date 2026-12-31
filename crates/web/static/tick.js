// I timer della pagina rallentano quando è in secondo piano; qui no.
onmessage = (e) => setInterval(() => postMessage(0), e.data);
