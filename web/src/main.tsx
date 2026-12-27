import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import { Hud } from "./components/Hud";
import "./index.css";

let label = "main";
try {
  label = getCurrentWindow().label;
} catch {
  // 非 Tauri 环境（仅开发预览）按主窗口渲染
}

if (label === "hud") {
  document.documentElement.classList.add("hud-window");
  document.body.classList.add("hud-window");
}

ReactDOM.createRoot(document.getElementById("root")!).render(label === "hud" ? <Hud /> : <App />);