#!/bin/bash
set -e
cd "$(dirname "$0")"
sudo pacman -S --needed rust mpv yt-dlp ffmpeg playerctl
pacman -Qi mpv-mpris >/dev/null 2>&1 || yay -S --needed mpv-mpris
mkdir -p ~/.config/mpv/scripts ~/Music/ALARMA-TETO
[ -f /usr/lib/mpv-mpris/mpris.so ] && ln -sf /usr/lib/mpv-mpris/mpris.so ~/.config/mpv/scripts/mpris.so
cargo build --release
systemctl --user stop alarma-teto.service 2>/dev/null || true
install -Dm755 target/release/alarma-teto ~/.local/bin/alarma-teto
install -Dm755 target/release/teto-player ~/.local/bin/teto-player
install -Dm644 alarma-teto.desktop ~/.local/share/applications/alarma-teto.desktop
install -Dm644 teto-player.desktop ~/.local/share/applications/teto-player.desktop
install -Dm644 alarma-teto.service ~/.config/systemd/user/alarma-teto.service
systemctl --user daemon-reload
systemctl --user enable --now alarma-teto.service
echo "Listo. Busca 'ALARMA TETO' y 'TETO PLAYER' en el launcher."
