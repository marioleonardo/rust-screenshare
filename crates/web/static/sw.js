// Gli avvisi a pagina chiusa. Il testo lo ha già preparato il server, come lo vuole chi lo legge.
addEventListener("install", () => skipWaiting());
addEventListener("activate", (e) => e.waitUntil(clients.claim()));

const pages = () => clients.matchAll({ type: "window", includeUncontrolled: true });

addEventListener("push", (e) => {
  const { title, text, with: chat } = e.data.json();
  const show = async () => {
    if ((await pages()).some((p) => p.focused)) return;
    const o = { body: text, tag: `chat-${chat}`, renotify: true, icon: "icon-192.png", badge: "icon-192.png" };
    await registration.showNotification(title, { ...o, data: { chat } });
  };
  e.waitUntil(show());
});

addEventListener("notificationclick", (e) => {
  e.notification.close();
  const { chat } = e.notification.data;
  const open = async () => {
    const [page] = await pages();
    if (!page) return clients.openWindow(`/#chat=${encodeURIComponent(chat)}`);
    page.postMessage({ chat });
    await page.focus();
  };
  e.waitUntil(open());
});
