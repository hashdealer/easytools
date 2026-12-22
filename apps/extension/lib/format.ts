import { t } from "./i18n";

export function bytes(n: number | undefined | null): string {
  if (n == null) return "—";
  const u = t.units;
  if (n < 1024) return `${n} ${u.b}`;
  const units = [u.kib, u.mib, u.gib];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) {
    v /= 1024;
    i++;
  }
  return `${v.toLocaleString("ru-RU", { maximumFractionDigits: v < 10 ? 1 : 0 })} ${units[i]}`;
}

export function size(n: number | undefined | null, estimated = false): string {
  if (n == null) return t.source.sizeUnknown;
  return `${estimated ? "≈ " : ""}${bytes(n)}`;
}

export function speed(n: number | undefined | null): string {
  return n == null ? "—" : `${bytes(n)}${t.units.perSec}`;
}

export function duration(sec: number | undefined | null): string {
  if (sec == null) return "—";
  const u = t.units;
  const s = Math.max(0, Math.round(sec));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  if (h) return `${h} ${u.h} ${m} ${u.m}`;
  if (m) return `${m} ${u.m} ${r} ${u.s}`;
  return `${r} ${u.s}`;
}

export function percent(p: number | undefined | null): string {
  return p == null ? "" : `${Math.floor(p * 100)}%`;
}
