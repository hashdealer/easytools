import { t } from "@/lib/i18n";

export function Converter() {
  return (
    <section className="max-w-2xl space-y-3">
      <h2 className="text-xl font-semibold">{t.dashboard.converter.title}</h2>
      <p className="text-muted-foreground">{t.dashboard.converter.later}</p>
    </section>
  );
}
