// Interaction only. Grimoire owns all styles; JS changes semantic state.
const toggle = document.querySelector('[data-testid="theme-toggle"]');

function setTheme(theme) {
  document.documentElement.dataset.theme = theme;
  const dark = theme === 'dark';
  toggle.setAttribute('aria-pressed', String(dark));
  toggle.setAttribute('aria-label', `Switch to ${dark ? 'light' : 'dark'} theme`);
  toggle.querySelector('[data-theme-label]').textContent = dark ? 'Light' : 'Dark';
}

// Storage can be disabled by the browser. Switching still works in this page.
try {
  setTheme(localStorage.getItem('forma-theme') === 'dark' ? 'dark' : 'light');
} catch {
  setTheme('light');
}
toggle.addEventListener('click', () => {
  const theme = document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark';
  setTheme(theme);
  try {
    localStorage.setItem('forma-theme', theme);
  } catch {
    // Persistence is optional; no form data is ever stored.
  }
});

const prices = {
  monthly: { solo: 0, studio: 18, collective: 32 },
  annual: { solo: 0, studio: 15, collective: 27 },
};
for (const button of document.querySelectorAll('[data-period]')) {
  button.addEventListener('click', () => {
    const period = button.dataset.period;
    for (const item of document.querySelectorAll('[data-period]')) {
      item.setAttribute('aria-pressed', String(item === button));
    }
    for (const price of document.querySelectorAll('[data-price]')) {
      price.textContent = prices[period][price.dataset.price];
    }
    for (const note of document.querySelectorAll('[data-billing-note]')) {
      if (note.textContent !== 'Free, always') {
        note.textContent = `Per person · billed ${period === 'annual' ? 'yearly' : 'monthly'}`;
      }
    }
  });
}

const form = document.querySelector('[data-testid="signup-form"]');
if (form) {
  const plan = new URLSearchParams(location.search).get('plan');
  if (['solo', 'studio', 'collective'].includes(plan)) form.elements.plan.value = plan;
  const status = document.querySelector('[data-testid="form-status"]');
  form.addEventListener('input', () => { status.textContent = ''; });
  form.addEventListener('submit', event => {
    event.preventDefault();
    const workspace = form.elements.workspace.value.trim();
    status.textContent = `Your space “${workspace}” is ready to imagine. This is a local preview — nothing was sent or saved.`;
  });
}
