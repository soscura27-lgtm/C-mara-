# Novedades de Lente

Cada versión nueva va arriba. La app muestra estas notas en Ajustes ▸ Actualizaciones.

## 1.3.1
- Estabilizador rehecho: ahora mide en la imagen cuánto se mueve todo en cada cuadro. De cerca (insectos), casi todo el temblor es mover el celular de lado, y eso el giroscopio no lo ve; el giroscopio queda para el giro y para cuando la imagen no tiene textura.
- Graba en 4K por dentro cuando el video es 1080p: el zoom se hace en la GPU y el sobrante es margen para corregir sin perder detalle.
- Súper estable es ahora el estabilizador por defecto.
- Aviso «📏 Muy cerca» cuando estás más cerca de lo que la lente puede enfocar, con la distancia mínima y qué hacer.
- De cerca (Insectos, Macro), el enfoque continuo del video reacciona más rápido.
- Tutorial: tema nuevo «Si de muy cerca se ve borroso».

## 1.3.0
- Tutorial de todas las funciones (botón ❓ abajo a la derecha y en Ajustes): 59 temas, despacio y paso a paso; cada paso aparece cuando tú quieres.
- En cada tema, «😕 No entendí» da una segunda explicación más fácil, con un ejemplo de todos los días.
- «🔊 Escuchar» lo lee en voz alta, un poco despacio; «📷 Probarlo ahora» te lleva a usarlo.
- Deja el dedo sobre cualquier botón (o escena, o pestaña de Pro) y se abre su explicación.
- En Ajustes, cada sección tiene «❓ ¿Qué es?».
- La primera vez, la app ofrece el tutorial.
- Las flechas (← →) ya no salen como cuadritos.

## 1.2.0
- Estabilizador nuevo (botón ✋ arriba en VIDEO, también en Ajustes ▸ Estabilizador):
  - Estándar: el de la cámara, ahora también en la vista previa si el celular lo permite.
  - Súper estable: propio, con el giroscopio a 200 lecturas por segundo; corrige cada cuadro (giro, inclinación y rotación) con un recorte de 1.2× y deja el movimiento suave.
  - Fijo (trípode): la toma se queda quieta mientras alcance el recorte (1.35×).
  - Lo que ves en pantalla es lo mismo que se graba.
- Fotos: "disparo estable" espera un instante a que el pulso se quede quieto antes de disparar (toca otra vez para disparar ya).
- Diagnóstico muestra el giroscopio, los modos de estabilización de la cámara y el OIS.

## 1.1.1
- Contorno de enfoque rehecho: ya no pinta puntos rojos en cosas borrosas muy contrastadas (cables, luces) ni en el grano; solo marca lo que de verdad está nítido, incluidas líneas finas como patas o antenas.
- Macro ahora usa la lente principal con 2× (enfoca sola y tiene mucha más resolución). La lente macro de 2 MP sigue en el botón 🔬, con aviso de que su enfoque es fijo (unos 4 cm).
- Colores más naturales: menos saturación en las fotos de Macro, Plantas, Acuático, Atardecer, Anochecer y HDR.
- Íconos que salían como cuadritos (apilar enfoque, intervalómetro, diagnóstico) arreglados.

## 1.1.0
- Enfoque arreglado en todas las escenas: antes de cada foto la cámara enfoca y espera a que confirme (ya no dispara desenfocado).
- Tocar para enfocar hace un barrido nuevo en ese punto; el cuadro se pone verde al enfocar y rojo si no pudo (con aviso de "aléjate un poco" de cerca).
- Enfoque manual con barra ⌖ en cualquier escena, con lupa ×3 y contorno mientras lo mueves.
- El contorno de enfoque (las líneas rojas) se queda en Insectos, Macro y Plantas, ahora con explicación, botón ◎ para apagarlo y elección de color.
- Nuevas escenas: 🔬 Macro (usa la lente macro si el celular la deja), 🌿 Plantas (verdes vivos y textura) y 🐟 Acuático (recupera el rojo bajo el agua, también en video).
- Apilar enfoque en Macro y Plantas: 8 tomas de cerca a lejos en una foto toda nítida.
- Pro completo: ISO y velocidad con prioridad (el otro se ajusta solo), balance en grados Kelvin, perfiles Normal/Vivo/Plano, RAW (DNG), horquillado de 3 o 5 fotos e intervalómetro.
- HDR en Auto, foto 16:9, ráfaga manteniendo el obturador, cuadrícula de tercios/4×4/áurea.
- Video con calidad Alta y Máxima y medidor del micrófono.
- Busca también las lentes que el sistema esconde (gran angular o macro) y vuelve a la principal si no dejan usarlas.
- Nueva pantalla Ajustes ▸ Diagnóstico: autoprueba de todas las escenas en foto y video, lista de cámaras y registro de errores.

## 1.0.0
- Primera versión: cámara nativa en Rust para Android.
- Escenas para foto y video: Auto, Insectos, Luna, Atardecer, Anochecer y Pro.
- Luna, Atardecer y Anochecer juntan varias tomas alineadas para quitar ruido y salvar el cielo.
- Insectos: enfoque cercano, contorno de nitidez, ráfaga y velocidad rápida para congelar movimiento.
- Pro: ISO, velocidad, enfoque y balance de blancos manuales.
- Video 720p/1080p/4K, 30/60 cps, H.264 o HEVC, estabilización, pausa, timelapse y cámara lenta.
- Zoom con pellizco y lentes, toque para enfocar, bloqueo AE/AF, temporizador, flash y linterna.
- Cuadrícula, nivel del horizonte, histograma, cebra y sugerencias de escena.
- Botones de volumen como disparador.
- Actualizaciones automáticas desde GitHub.
