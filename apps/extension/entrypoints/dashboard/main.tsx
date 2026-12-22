import { createRoot } from "react-dom/client";
import "@/assets/theme.css";
import { registerPageTab } from "@/lib/platform";
import { App } from "./App";

void registerPageTab("dashboard");
createRoot(document.getElementById("root")!).render(<App />);
