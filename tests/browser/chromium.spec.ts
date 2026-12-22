// Real-browser check: Chromium + unpacked extension + Native Messaging host + engine.
// Chromium is launched with an isolated profile; the host manifest is written into
// that profile, so no real browser profile on the machine is touched.
import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { type BrowserContext, chromium, expect, test } from "@playwright/test";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const ext = join(root, "apps/extension/dist/chrome-mv3");
const extId = readFileSync(join(root, "apps/extension/keys/dev-extension-id.txt"), "utf8").trim();
const bin = (n: string) => join(root, "target/debug", n);
const MIB = 1024 * 1024;

let stand: ChildProcess;
let standUrl = "";
let tmp = "";
let context: BrowserContext;
let downloads = "";

test.beforeAll(async () => {
  for (const b of ["easytools-host", "easytools-engine", "easytools-stand"]) {
    if (!existsSync(bin(b))) throw new Error(`missing ${b}: cargo build --workspace`);
  }
  if (!existsSync(join(ext, "manifest.json"))) throw new Error("build the extension: pnpm ext:build");
  const port = 18000 + Math.floor(Math.random() * 1000);
  stand = spawn(bin("easytools-stand"), [String(port)], { stdio: ["ignore", "ignore", "pipe"] });
  await new Promise<void>((ok, fail) => {
    stand.stderr!.on("data", (d) => String(d).includes("easytools-stand on") && ok());
    stand.on("exit", () => fail(new Error("stand exited")));
  });
  standUrl = `http://127.0.0.1:${port}`;

  tmp = mkdtempSync("/tmp/etb-");
  const profile = join(tmp, "profile");
  downloads = join(tmp, "Загрузки тест");
  execFileSync("node", [join(root, "installers/dev/register.mjs"), "--chromium-user-data-dir", profile]);
  context = await chromium.launchPersistentContext(profile, {
    channel: "chromium",
    headless: true,
    args: [`--disable-extensions-except=${ext}`, `--load-extension=${ext}`],
    env: {
      ...process.env,
      EASYTOOLS_DATA_DIR: join(tmp, "data"),
      EASYTOOLS_DOWNLOAD_DIR: downloads,
      EASYTOOLS_TEST_ALLOW_LOOPBACK: "1",
      EASYTOOLS_IDLE_SECS: "5",
    } as Record<string, string>,
  });
});

test.afterAll(async () => {
  await context?.close();
  stand?.kill();
  // Stop the engine started for this profile (it would exit by itself after 5 s).
  try {
    const pid = Number(readFileSync(join(tmp, "data/engine.lock"), "utf8"));
    if (pid) process.kill(pid, "SIGTERM");
  } catch {}
  await new Promise((r) => setTimeout(r, 1000));
  rmSync(tmp, { recursive: true, force: true });
});

test("extension loads with the pinned dev ID; an installed engine skips the setup screen", async () => {
  const sw = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
  expect(sw.url()).toContain(extId);
  // The engine is already registered: onInstalled goes straight to EasyTools, not to setup.
  const dash =
    context.pages().find((p) => p.url().includes("dashboard.html")) ??
    (await context.waitForEvent("page", (p) => p.url().includes("dashboard.html")));
  await expect(dash.getByText("Chrome и Firefox одного пользователя")).toBeVisible({ timeout: 20_000 });
  expect(context.pages().some((p) => p.url().includes("setup.html"))).toBe(false);
});

test("popup: inspect → download → file on disk with the right SHA-256", async () => {
  const size = 20 * MIB;
  const url = `${standUrl}/f/real-browser.bin?size=${size}&rate=${4 * MIB}`;
  const expected = createHash("sha256").update(Buffer.from(await (await fetch(url)).arrayBuffer())).digest("hex");

  const popup = await context.newPage();
  await popup.goto(`chrome-extension://${extId}/popup.html`);
  await expect(popup.getByRole("status").first()).toBeVisible();
  await popup.getByLabel("Ссылка").fill(url);
  await popup.getByRole("button", { name: "Проверить" }).click();
  await expect(popup.getByText("20 МиБ")).toBeVisible({ timeout: 20_000 });
  await expect(popup.getByText("aria2c, несколько соединений")).toBeVisible();
  await popup.getByRole("button", { name: "Скачать" }).click();
  await expect(popup.getByText("Готово", { exact: true })).toBeVisible({ timeout: 60_000 });

  // Closing and reopening the popup keeps the choice; "Download" again → same job.
  await popup.close();
  const again = await context.newPage();
  await again.goto(`chrome-extension://${extId}/popup.html`);
  await expect(again.getByLabel("Ссылка")).toHaveValue(url);
  await again.getByRole("button", { name: "Скачать" }).click();
  await again.waitForTimeout(1500);

  const files = readdirSync(downloads).filter((f) => !f.startsWith("."));
  expect(files).toEqual(["real-browser.bin"]);
  const actual = createHash("sha256").update(readFileSync(join(downloads, files[0]))).digest("hex");
  expect(actual).toBe(expected);

  // History shows the job and its checksum; "All downloads" focuses one dashboard tab.
  await again.getByRole("button", { name: "Все загрузки" }).click();
  await again.getByRole("button", { name: "Все загрузки" }).click();
  await again.waitForTimeout(1000);
  const dashboards = context.pages().filter((p) => p.url().includes("dashboard.html"));
  expect(dashboards).toHaveLength(1);
  const dash = dashboards[0];
  await dash.goto(`chrome-extension://${extId}/dashboard.html#/history`);
  await expect(dash.getByText(`SHA-256: ${expected}`)).toBeVisible({ timeout: 10_000 });
});

test("unsafe link is refused with an explanation", async () => {
  const page = await context.newPage();
  await page.goto(`chrome-extension://${extId}/dashboard.html#/home`);
  await page.getByLabel("Ссылка").fill("http://169.254.169.254/latest/meta-data");
  await page.getByRole("button", { name: "Проверить" }).click();
  await expect(page.getByRole("alert")).toContainText("локальный или служебный адрес");
});

test("AT01: no engine → one command to copy → engine found by itself, EasyTools opens", async () => {
  const dir = mkdtempSync("/tmp/etb-missing-");
  const profile = join(dir, "profile");
  const ctx = await chromium.launchPersistentContext(profile, {
    channel: "chromium",
    headless: true,
    args: [`--disable-extensions-except=${ext}`, `--load-extension=${ext}`],
    env: { ...process.env, EASYTOOLS_DATA_DIR: join(dir, "data"), EASYTOOLS_DOWNLOAD_DIR: join(dir, "dl"), EASYTOOLS_IDLE_SECS: "5" } as Record<string, string>,
  });
  try {
    const setup = ctx.pages().find((p) => p.url().includes("setup.html")) ?? (await ctx.waitForEvent("page", (p) => p.url().includes("setup.html")));
    await expect(setup.getByRole("heading", { name: "Добро пожаловать в EasyTools" })).toBeVisible({ timeout: 20_000 });
    // No build commands, stages or architecture pickers for the user; one command to copy.
    await expect(setup.getByText(/cargo build|этап|Архитектура/)).toHaveCount(1); // the dev-build note only
    const command = setup.locator("code");
    await expect(command).toContainText("local-install.mjs");
    await ctx.grantPermissions(["clipboard-read", "clipboard-write"]);
    await setup.getByRole("button", { name: "Скопировать команду" }).click();
    await expect(setup.getByRole("button", { name: "✓ Команда скопирована" })).toBeVisible();
    expect(await setup.evaluate(() => navigator.clipboard.readText())).toBe(await command.innerText());
    await expect(setup.getByText("Ожидание установки EasyTools Engine…")).toBeVisible();
    // "Run the command": register the host. The page notices by itself and opens EasyTools.
    execFileSync("node", [join(root, "installers/dev/register.mjs"), "--chromium-user-data-dir", profile]);
    await expect(setup.getByText("EasyTools подключён")).toBeVisible({ timeout: 20_000 });
    await expect(setup).toHaveURL(/dashboard\.html#\/home/, { timeout: 10_000 });
  } finally {
    await ctx.close();
    try {
      process.kill(Number(readFileSync(join(dir, "data/engine.lock"), "utf8")), "SIGTERM");
    } catch {}
    rmSync(dir, { recursive: true, force: true });
  }
});

test("settings show update status; a development engine says it updates from source", async () => {
  const page = await context.newPage();
  await page.goto(`chrome-extension://${extId}/dashboard.html#/settings`);
  await expect(page.getByRole("heading", { name: "Обновления" })).toBeVisible({ timeout: 20_000 });
  await page.getByRole("button", { name: "Проверить сейчас" }).click();
  await expect(page.getByText("Сборка для разработки: обновляется из исходного кода.")).toBeVisible({ timeout: 20_000 });
  await page.close();
});
