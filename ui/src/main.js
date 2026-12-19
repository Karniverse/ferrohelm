import { mount } from 'svelte';
import './app.css';
import App from './App.svelte';

const savedTheme = localStorage.getItem('fh-theme');
if (savedTheme === 'light' || savedTheme === 'dark') {
  document.documentElement.dataset.theme = savedTheme;
}

mount(App, { target: document.getElementById('app') });
