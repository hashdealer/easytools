#!/bin/sh
# Remove EasyTools Engine (macOS, Linux) for the current user.
#
#   curl -fsSL https://github.com/<repo>/releases/latest/download/uninstall.sh | sh
#   … | sh -s -- --purge     # also delete history and settings
#
# Removes the browser registrations and the program files. History and settings are kept
# unless --purge is given. Downloaded files (Downloads/EasyTools) are never touched.
set -eu

say() { printf '%s\n' "$*"; }

main() {
	purge=0
	for a in "$@"; do
		case "$a" in
		--purge) purge=1 ;;
		*) say "Неизвестный параметр: $a" >&2; exit 2 ;;
		esac
	done
	[ -n "${HOME:-}" ] || { say "Ошибка: переменная HOME не задана" >&2; exit 1; }
	case "$(uname -s)" in
	Darwin) DATA="$HOME/Library/Application Support/EasyTools" ;;
	*) DATA="${XDG_DATA_HOME:-$HOME/.local/share}/easytools" ;;
	esac
	app="$DATA/app"
	say "Удаление EasyTools Engine"

	# Stop the engine; it records interrupted jobs and exits cleanly on SIGTERM.
	pid=$(cat "$DATA/engine.lock" 2>/dev/null || true)
	case "$pid" in
	'' | *[!0-9]*) ;;
	*)
		if ps -p "$pid" -o comm= 2>/dev/null | grep -q easytools-engine; then
			say "  • Останавливаем движок (незавершённые задачи будут прерваны)…"
			kill -TERM "$pid" 2>/dev/null || true
			i=0
			while [ $i -lt 100 ] && kill -0 "$pid" 2>/dev/null; do
				sleep 0.1
				i=$((i + 1))
			done
			kill -KILL "$pid" 2>/dev/null || true
		fi
		;;
	esac

	say "  • Отключаем от браузеров…"
	if [ -x "$app/bin/easytools-host" ] && "$app/bin/easytools-host" --unregister >/dev/null 2>&1; then
		:
	else
		# The host is missing or broken: remove the manifests it would have written.
		for d in \
			"$HOME/Library/Application Support/Google/Chrome" \
			"$HOME/Library/Application Support/Google/Chrome Beta" \
			"$HOME/Library/Application Support/Google/Chrome for Testing" \
			"$HOME/Library/Application Support/Chromium" \
			"$HOME/Library/Application Support/Microsoft Edge" \
			"$HOME/Library/Application Support/BraveSoftware/Brave-Browser" \
			"$HOME/Library/Application Support/Vivaldi" \
			"$HOME/Library/Application Support/Yandex/YandexBrowser" \
			"$HOME/Library/Application Support/Mozilla" \
			"${XDG_CONFIG_HOME:-$HOME/.config}/google-chrome" \
			"${XDG_CONFIG_HOME:-$HOME/.config}/google-chrome-beta" \
			"${XDG_CONFIG_HOME:-$HOME/.config}/chromium" \
			"${XDG_CONFIG_HOME:-$HOME/.config}/microsoft-edge" \
			"${XDG_CONFIG_HOME:-$HOME/.config}/BraveSoftware/Brave-Browser" \
			"${XDG_CONFIG_HOME:-$HOME/.config}/vivaldi" \
			"${XDG_CONFIG_HOME:-$HOME/.config}/yandex-browser"; do
			rm -f "$d/NativeMessagingHosts/app.easytools.engine.json"
		done
		rm -f "$HOME/.mozilla/native-messaging-hosts/app.easytools.engine.json"
	fi

	say "  • Удаляем программу…"
	rm -rf "$app"
	if [ "$purge" = 1 ]; then
		say "  • Удаляем историю и настройки…"
		rm -rf "$DATA"
		[ -n "${XDG_RUNTIME_DIR:-}" ] && rm -rf "$XDG_RUNTIME_DIR/easytools"
	fi
	say ""
	say "Готово. EasyTools Engine удалён."
	[ "$purge" = 1 ] || say "История и настройки сохранены в $DATA (удалить: добавьте --purge)."
	say "Скачанные файлы не затронуты. Расширение удаляется в настройках браузера."
}

main "$@"
