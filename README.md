# Lente — cámara nativa en Rust para Android

App de cámara hecha 100 % en Rust (sin WebView ni Java propio): Camera2 del NDK, OpenGL ES 3,
MediaCodec, AAudio y egui para la interfaz. Pensada para el Redmi Note 13 Pro 5G, pero funciona en
cualquier Android 11 o más nuevo con procesador ARM de 64 bits.

## Qué trae

| Escena | Foto | Video |
|---|---|---|
| ☀ Auto | Foto normal del procesador de la cámara, flash, temporizador | Video normal |
| 🐞 Insectos | Enfoque cercano, contorno de nitidez, zoom 2×, ráfaga y 1/500 s para congelar | Enfoque cercano y contorno |
| 🔬 Macro | Lente macro (si el sistema la deja) o zoom 2×, 4 tomas con detalle, apilado de enfoque | Enfoque cercano y contorno |
| 🌿 Plantas | Verdes vivos, textura de hojas, apilado de enfoque para flores | Perfil vivo |
| 🌙 Luna | Exposición automática para la luna, enfoque a infinito, zoom 4×, apila 10 tomas y realza cráteres | Exposición para la luna |
| 🌅 Atardecer | Apila 6 tomas a −1 EV: cielo sin quemar y sombras rescatadas, colores cálidos | Balance cálido y −0.7 EV |
| 🌃 Anochecer | Apila 8–12 tomas alineadas (más largas si detecta tripié): menos ruido, más luz | Más luz y menos ruido |
| 🐟 Acuático | Balance propio que recupera el rojo, 4 tomas a 1/125 s | Balance corregido en vivo |
| 🎯 Pro | ISO/velocidad con prioridad, enfoque, Kelvin, perfiles, RAW (DNG), horquillado, intervalómetro | Lo mismo en video |

Estabilizador de video: Estándar (el de la cámara), Súper estable y Fijo (propios, con giroscopio y
corrección por cuadro en la GPU), y "disparo estable" en fotos. Antes de cada foto la cámara enfoca y
espera la confirmación. Enfoque manual ⌖ con lupa en cualquier
escena, HDR en Auto, foto 4:3 o 16:9, ráfaga manteniendo el obturador, autoprueba y registro en
Ajustes ▸ Diagnóstico.

Además: zoom con pellizco y botones de lente, toque para enfocar (mantener = bloqueo AE/AF),
barra de exposición, cuadrícula, nivel del horizonte, histograma, cebra, sugerencia automática de
escena, botones de volumen como disparador, video 720p/1080p/4K a 30/60 cps en H.264 o HEVC con
estabilización, pausa, timelapse (×5 a ×120) y cámara lenta ×2.

Tutorial dentro de la app (botón ❓): cada función explicada despacio, con «No entendí» para una
segunda explicación más fácil y lectura en voz alta. Dejar el dedo sobre un botón abre su ayuda.

Fotos y videos se guardan en **DCIM/Lente**.

## Actualizaciones automáticas

La app revisa las versiones publicadas de este repositorio (Ajustes ▸ Actualizaciones). Para
publicar una versión nueva:

1. Sube el número en `Cargo.toml` (`version = "1.0.1"`).
2. Escribe las novedades arriba en `CHANGELOG.md` con el título `## 1.0.1`.
3. Haz push a `main`. GitHub Actions compila, prueba y publica el APK como versión `v1.0.1`.

La app lo detecta, lo descarga y abre el instalador. El APK siempre se firma con la misma llave
(`android/lente.keystore`), así que se instala encima sin perder nada.

## Compilar a mano

```bash
rustup target add aarch64-linux-android
export ANDROID_HOME=~/Android/Sdk ANDROID_NDK_HOME=~/Android/Sdk/ndk/<versión>
bash scripts/build-apk.sh        # deja build/Lente-<versión>.apk
cargo test --release             # pruebas del apilado, EXIF y versiones (en la PC)
```

## Estructura

- `src/camera.rs` — Camera2 NDK: capacidades, sesión, pedidos (enfoque, exposición, zoom...).
- `src/gfx.rs` — EGL/GLES: vista previa sin copias (AHardwareBuffer → textura), contorno y cebra.
- `src/imaging.rs` — alineación y apilado multi-toma, apilado de enfoque, recetas por escena (Rust puro, con pruebas).
- `src/color.rs` — balance en Kelvin con las matrices del sensor y curvas de perfil (con pruebas).
- `src/dng.rs` — escritor de RAW DNG (con pruebas).
- `src/logbuf.rs` — registro en memoria para la pantalla de diagnóstico.
- `src/tutorial.rs` — tutorial: cada función explicada en pasos cortos y con una segunda explicación más fácil (con pruebas).
- `src/stab.rs` — estabilizador con giroscopio: integración, cámara virtual suave y homografía (con pruebas).
- `src/stacker.rs` — hilo que junta las tomas YUV y comprime a JPEG con el codificador del sistema.
- `src/recorder.rs` — video: MediaCodec + AAudio + AMediaMuxer, pausa, timelapse, cámara lenta.
- `src/app.rs` / `src/ui.rs` — lógica y pantalla (egui).
- `src/update.rs` — actualizaciones desde GitHub Releases.
- `src/android.rs` — JNI a APIs del sistema (permisos, galería, descargas, vibración).
