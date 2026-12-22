import { mount } from "svelte";
import "./app.css";
import App from "./App.svelte";
import { phone } from "./lib/phone.svelte";
import Phone from "./Phone.svelte";

const app = mount(phone ? Phone : App, { target: document.getElementById("app")! });

export default app;
