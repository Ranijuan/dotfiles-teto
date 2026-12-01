
# hypr-visualizer (programa de otro autor)

Repo: https://github.com/mir4zul/hypr-visualizer (MIT, v0.5.0)
Instalado el 1-dic-2026 con su install.sh. NO está en el AUR.

## Reinstalar si se daña la PC
1. Dependencias:
   sudo pacman -S --needed base-devel git pkgconf wayland wayland-protocols cairo libpulse python gtk4 python-gobject python-pillow
2. Bajar el código:
   git clone https://github.com/mir4zul/hypr-visualizer.git ~/hypr-visualizer-src
3. Leer el instalador antes de correrlo:
   less ~/hypr-visualizer-src/install.sh
4. Instalar SIN lockscreen (uso Caelestia, no DMS):
   cd ~/hypr-visualizer-src && ./install.sh --no-lockscreen
5. Mi config ya está en git: ~/.config/hypr-visualizer/config
6. Scripts míos: ~/.config/bin/hypr-visualizer-settings y sync-hypr-visualizer-colors

## Cuidado
- NO correr uninstall.sh: borra el binario y quita líneas de hyprland.lua.
- Respaldo del binario: ~/respaldo-visualizer (fuera de git).
- Logs: ~/.local/state/hypr-visualizer/visualizer.log