const toggle = document.querySelector('#theme');
let theme = localStorage.getItem('morrow-theme') === 'dark' ? 'dark' : 'light';
function applyTheme() {
  document.documentElement.dataset.theme = theme;
  toggle.setAttribute('aria-pressed', String(theme === 'dark'));
  toggle.textContent = theme === 'dark' ? 'Light mode' : 'Dark mode';
}
applyTheme();
toggle.addEventListener('click', () => {
  theme = theme === 'dark' ? 'light' : 'dark';
  localStorage.setItem('morrow-theme', theme);
  applyTheme();
});
let selected = '09:00';
for (const button of document.querySelectorAll('[data-slot]')) {
  button.addEventListener('click', () => {
    selected = button.dataset.slot;
    for (const slot of document.querySelectorAll('[data-slot]')) {
      slot.setAttribute('aria-pressed', String(slot === button));
    }
    document.querySelector('#receipt').hidden = true;
  });
}
document.querySelector('#booking').addEventListener('submit', event => {
  event.preventDefault();
  document.querySelector('#receipt-text').textContent = `Thursday, 19 November · Arrival ${selected} · Garden room · £24.00. Preview reservation confirmed.`;
  document.querySelector('#receipt').hidden = false;
});
