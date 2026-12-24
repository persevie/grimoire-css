// An imported output: Vite updates it without a page reload.
import './grimoire.css';
import { Card } from './Card.js';

const app = document.getElementById('app');
app.innerHTML = Card();

// The component module updates in place.
if (import.meta.hot) {
  import.meta.hot.accept('./Card.js', (module) => {
    app.innerHTML = module.Card();
  });
}
