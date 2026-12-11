//! Tutorial de todas las funciones: explicado despacio, con pasos cortos y, para quien no
//! entienda a la primera, una segunda explicación más directa ("Dicho más fácil").
//!
//! Solo datos (Rust puro): se prueba en la PC que no falte nada.

use crate::settings::Scene;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Basics,
    Scenes,
    PhotoTop,
    VideoTop,
    Tools,
    Pro,
    Screen,
    Settings,
}

impl Group {
    pub const ALL: [Group; 8] = [
        Group::Basics,
        Group::Scenes,
        Group::PhotoTop,
        Group::VideoTop,
        Group::Tools,
        Group::Pro,
        Group::Screen,
        Group::Settings,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Group::Basics => "Lo básico",
            Group::Scenes => "Las escenas (modos)",
            Group::PhotoTop => "Botones de arriba (en FOTO)",
            Group::VideoTop => "Botones de arriba (en VIDEO)",
            Group::Tools => "Botones de la derecha",
            Group::Pro => "Modo Pro",
            Group::Screen => "Lo que ves en la pantalla",
            Group::Settings => "Ajustes",
        }
    }
}

/// Pestañas del panel Pro (para el botón "Probarlo").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProTab {
    Iso,
    Shutter,
    Focus,
    Balance,
    Ev,
    Profile,
    More,
}

/// Qué hace el botón "Probarlo ahora".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Try {
    None,
    Photo,
    Video,
    Scene(Scene),
    Pro(ProTab),
    Settings,
    Diagnostics,
}

pub struct Topic {
    pub id: &'static str,
    pub group: Group,
    pub icon: &'static str,
    pub title: &'static str,
    /// ¿Qué es? (una o dos frases cortas).
    pub what: &'static str,
    /// ¿Cómo se usa? (pasos cortos, uno por uno).
    pub steps: &'static [&'static str],
    /// Segunda explicación, más directa, con un ejemplo de la vida diaria.
    pub simple: &'static str,
    pub try_it: Try,
}

macro_rules! topic {
    ($id:expr, $g:ident, $icon:expr, $title:expr, $what:expr, [$($s:expr),+ $(,)?], $simple:expr, $try:expr) => {
        Topic {
            id: $id,
            group: Group::$g,
            icon: $icon,
            title: $title,
            what: $what,
            steps: &[$($s),+],
            simple: $simple,
            try_it: $try,
        }
    };
}

pub static TOPICS: &[Topic] = &[
    // ------------------------------------------------------------------ Lo básico
    topic!(
        "foto",
        Basics,
        "📷",
        "Tomar una foto",
        "El círculo blanco grande de abajo toma la foto.",
        [
            "Toca la palabra FOTO (abajo) para estar en modo foto.",
            "Apunta el celular a lo que quieres fotografiar.",
            "Toca una vez el círculo blanco.",
            "Oyes un clic: la foto ya se guardó.",
        ],
        "Es como una cámara de verdad: apuntas y aprietas el botón blanco. Con un toque basta.",
        Try::Photo
    ),
    topic!(
        "video",
        Basics,
        "🎥",
        "Grabar un video",
        "En modo VIDEO, el círculo rojo empieza y termina la grabación.",
        [
            "Toca la palabra VIDEO (abajo).",
            "Toca el círculo rojo. Arriba aparece el tiempo que llevas.",
            "Para terminar, toca el cuadrado rojo.",
            "Espera el aviso «Video guardado».",
        ],
        "Rojo redondo = empezar. Rojo cuadrado = terminar. Todo lo que pase entre los dos toques queda en el video.",
        Try::Video
    ),
    topic!(
        "pausa",
        Basics,
        "⏸",
        "Pausar un video",
        "Mientras grabas, el botón de la izquierda detiene el video un momento sin terminarlo.",
        [
            "Empieza a grabar un video.",
            "Toca ⏸ (a la izquierda del botón rojo). El video se detiene.",
            "Toca ▶ para seguir grabando en el mismo video.",
        ],
        "Es como poner pausa a una película: el video no se corta en dos, solo se detiene y luego sigue.",
        Try::Video
    ),
    topic!(
        "galeria",
        Basics,
        "🖼",
        "Ver tus fotos y videos",
        "El cuadrito de abajo a la izquierda muestra tu última foto o video.",
        ["Toma una foto.", "Toca el cuadrito de abajo a la izquierda.", "Se abre tu galería con esa foto.",],
        "Ese cuadrito es una ventanita a tu galería. Todo se guarda en la carpeta DCIM/Lente.",
        Try::Photo
    ),
    topic!(
        "girar",
        Basics,
        "🔄",
        "Cámara de selfie",
        "El botón 🔄 de abajo a la derecha cambia entre la cámara de atrás y la de adelante.",
        [
            "Toca 🔄.",
            "Ahora te ves a ti (cámara de adelante).",
            "Toca 🔄 otra vez para volver a la de atrás.",
        ],
        "Un toque: te ves tú. Otro toque: ves lo que tienes enfrente.",
        Try::Photo
    ),
    topic!(
        "zoom",
        Basics,
        "🔍",
        "Acercar y alejar (zoom)",
        "Puedes acercar la imagen con dos dedos o con los circulitos que tienen números.",
        [
            "Pon dos dedos sobre la imagen y sepáralos para acercar.",
            "Júntalos para alejar.",
            "O toca los circulitos 1, 2, 5 o 10.",
            "El 0.7 (o 0.6) abre la imagen para que quepa más.",
        ],
        "El número dice cuántas veces más cerca: 2 es el doble de cerca. Separar los dedos es como caminar hacia la cosa.",
        Try::Photo
    ),
    topic!(
        "macro_lente",
        Basics,
        "🔬",
        "Botón 🔬 (lente macro)",
        "Si aparece 🔬 junto a los números, es una lente especial para ver cosas muy de cerca.",
        [
            "Toca 🔬.",
            "Pon el celular a unos 4 cm de lo que quieres ver (como el ancho de dos dedos).",
            "Acércate o aléjate despacio hasta que se vea claro.",
            "Toca el 1 para volver a la lente normal.",
        ],
        "Esa lente solo ve bien a una distancia fija y no enfoca sola: tú mueves el celular hasta que se vea claro.",
        Try::Scene(Scene::Macro)
    ),
    topic!(
        "enfocar",
        Basics,
        "🎯",
        "Tocar para enfocar",
        "Al tocar la imagen, la cámara enfoca ese punto: lo deja nítido (claro, no borroso).",
        [
            "Toca la imagen justo donde está lo importante.",
            "Aparece un cuadro. Blanco = está buscando.",
            "Verde = listo, ya se ve claro.",
            "Rojo = no pudo. Si estás muy cerca, aléjate un poco y toca otra vez.",
        ],
        "Le estás diciendo a la cámara «mira aquí». Cuando el cuadro se pone verde, ya lo ve bien.",
        Try::Photo
    ),
    topic!(
        "muy_cerca",
        Basics,
        "📏",
        "Si de muy cerca se ve borroso",
        "Cada lente solo enfoca desde cierta distancia. Más cerca que eso, nada sale nítido.",
        [
            "Si sale «📏 Muy cerca», aléjate un poco (unos dedos).",
            "Usa el zoom (2× o 5×) para que el insecto se vea grande desde ahí.",
            "Si aparece 🔬, esa lente sí enfoca muy de cerca (a unos 4 cm).",
        ],
        "Es como leer un papel pegado a los ojos: no se puede. Aléjalo un poco y usa el zoom para verlo grande.",
        Try::Scene(Scene::Insects)
    ),
    topic!(
        "bloquear",
        Basics,
        "🔒",
        "Bloquear el enfoque y la luz",
        "Si dejas el dedo apretado sobre la imagen, el enfoque y la luz se quedan fijos.",
        [
            "Deja el dedo sobre la imagen hasta que aparezca «🔒 AE/AF».",
            "Ahora puedes mover un poco el celular y no cambia.",
            "Toca otra parte de la imagen para quitar el bloqueo.",
        ],
        "Es como ponerle seguro: la cámara ya no cambia de idea aunque muevas el celular.",
        Try::Photo
    ),
    topic!(
        "luz",
        Basics,
        "☀",
        "Más luz o menos luz",
        "Después de tocar para enfocar, sale una barrita con ☀ para aclarar u oscurecer.",
        [
            "Toca la imagen para enfocar.",
            "Debajo del cuadro sale una barra con un punto dorado.",
            "Mueve el punto a la derecha: más clara.",
            "Muévelo a la izquierda: más oscura.",
        ],
        "Es como la perilla de un foco: si la foto sale muy oscura, mueve el punto a la derecha.",
        Try::Photo
    ),
    topic!(
        "volumen",
        Basics,
        "🔊",
        "Disparar con los botones de volumen",
        "Los botones de volumen del celular también toman fotos o graban.",
        [
            "Abre la cámara.",
            "Aprieta subir o bajar volumen: toma la foto.",
            "En VIDEO, empieza y termina la grabación.",
        ],
        "Sirve cuando no alcanzas la pantalla: con guantes, bajo el agua o con el celular en un soporte.",
        Try::Photo
    ),
    topic!(
        "rafaga_mantener",
        Basics,
        "⚡",
        "Ráfaga: mantener el botón",
        "Si dejas el dedo apretado en el círculo blanco, toma muchas fotos seguidas.",
        [
            "Deja el dedo sobre el círculo blanco.",
            "En medio de la imagen ves cuántas fotos lleva.",
            "Suelta el dedo para parar.",
        ],
        "Mientras aprietas, sigue tomando fotos. Luego eliges la mejor, como al tomar varias fotos a alguien que salta.",
        Try::Photo
    ),
    topic!(
        "disparo_estable",
        Basics,
        "✋",
        "Disparo estable",
        "Si tu mano se mueve, la cámara espera un instante a que esté quieta para que la foto no salga movida.",
        [
            "Toca el círculo blanco.",
            "Si aparece «✋ Quieto un instante…», no muevas el celular.",
            "La foto se toma sola en cuanto estás quieto.",
            "Si tienes prisa, toca otra vez y dispara de inmediato.",
        ],
        "La cámara espera a que dejes de temblar, como cuando alguien espera a que sonrías para tomar la foto.",
        Try::Photo
    ),
    topic!(
        "escenas",
        Basics,
        "🎞",
        "La fila de escenas",
        "La fila de dibujitos de abajo (Auto, Insectos, Macro, Luna…) cambia cómo trabaja la cámara.",
        [
            "Desliza la fila con el dedo hacia la izquierda para ver todas.",
            "Toca la escena que quieras: se pone dorada.",
            "Arriba sale un aviso corto de cómo usarla.",
        ],
        "Cada escena es un truco para algo distinto: bichos, la luna, de noche… Si no sabes cuál usar, usa Auto.",
        Try::Photo
    ),
    topic!(
        "sugerencia",
        Basics,
        "💡",
        "Sugerencias de escena",
        "En Auto, la cámara a veces pregunta «¿Modo Luna?» u otro modo que te puede servir.",
        ["Si aparece la pregunta arriba, tócala para cambiar a ese modo.", "Si no quieres, toca la ✖.",],
        "Es la cámara dándote un consejo. Puedes hacerle caso o no.",
        Try::Scene(Scene::Auto)
    ),
    // ------------------------------------------------------------------ Escenas
    topic!(
        "auto",
        Scenes,
        "☀",
        "Escena Auto",
        "La cámara decide todo sola. Sirve para casi todo.",
        [
            "Elige Auto en la fila de escenas.",
            "Apunta y toma la foto.",
            "Si hay mucho sol y mucha sombra a la vez, prende HDR (botón de la derecha).",
        ],
        "Auto es «no pienses, solo toma la foto».",
        Try::Scene(Scene::Auto)
    ),
    topic!(
        "insectos",
        Scenes,
        "🐞",
        "Escena Insectos",
        "Para bichos y cosas pequeñas que se mueven: acerca 2×, dispara muy rápido y toma varias fotos.",
        [
            "Elige Insectos.",
            "Acércate despacio para no asustarlo.",
            "Toca el insecto en la pantalla para enfocarlo.",
            "Toca el círculo: toma varias fotos de golpe (el ×5 de la derecha dice cuántas).",
        ],
        "Los bichos se mueven mucho. Por eso toma varias fotos muy rápido y luego eliges la que salió mejor.",
        Try::Scene(Scene::Insects)
    ),
    topic!(
        "macro",
        Scenes,
        "🔬",
        "Escena Macro",
        "Para ver cosas muy de cerca, como una moneda, una flor o una hormiga.",
        [
            "Elige Macro.",
            "Acerca el celular a unos 10 cm (como el largo de un dedo grande).",
            "Toca lo que quieres para enfocar. Cuadro verde = listo.",
            "Si no enfoca, aléjate un poquito.",
        ],
        "Macro es como una lupa. Si te acercas demasiado, todo se ve borroso: aléjate un poquito.",
        Try::Scene(Scene::Macro)
    ),
    topic!(
        "plantas",
        Scenes,
        "🌿",
        "Escena Plantas",
        "Hace que hojas y flores se vean con colores vivos y con detalle.",
        ["Elige Plantas.", "Apunta a la planta o flor.", "Toma la foto y no muevas el celular un segundo.",],
        "Es para que lo verde se vea bonito y las hojas se vean con sus rayitas.",
        Try::Scene(Scene::Plants)
    ),
    topic!(
        "luna",
        Scenes,
        "🌙",
        "Escena Luna",
        "Para fotografiar la luna sin que salga como una bola blanca.",
        [
            "Elige Luna (acerca 4× sola).",
            "Pon la luna en medio de la pantalla.",
            "Apoya el celular en algo firme o usa el temporizador ⏱.",
            "Toma la foto y espera a que termine el círculo de avance.",
        ],
        "La luna brilla mucho en un cielo negro. Este modo baja la luz para que se vean sus manchas.",
        Try::Scene(Scene::Moon)
    ),
    topic!(
        "atardecer",
        Scenes,
        "🌅",
        "Escena Atardecer",
        "Para cielos naranjas: el cielo no se pone blanco y lo oscuro se aclara.",
        ["Elige Atardecer.", "Apunta al cielo.", "Toma la foto y no te muevas mientras junta las fotos.",],
        "Junta varias fotos en una para que se vea bonito el cielo y también lo de abajo.",
        Try::Scene(Scene::Sunset)
    ),
    topic!(
        "anochecer",
        Scenes,
        "🌃",
        "Escena Anochecer",
        "Para lugares con poca luz o de noche.",
        [
            "Elige Anochecer.",
            "Sostén el celular firme o apóyalo.",
            "Toca el círculo y espera a que termine el círculo de avance.",
        ],
        "De noche hay poca luz. La cámara toma muchas fotos y las junta para que salga más clara y sin puntitos.",
        Try::Scene(Scene::Night)
    ),
    topic!(
        "acuatico",
        Scenes,
        "🐟",
        "Escena Acuático",
        "Para fotos bajo el agua: devuelve el color rojo que el agua quita.",
        [
            "Mete el celular en una funda contra agua. ¡Es importante!",
            "Elige Acuático antes de entrar al agua.",
            "Bajo el agua la pantalla no responde: usa los botones de volumen para disparar.",
        ],
        "El agua hace que todo se vea azul. Este modo arregla el color. Mojada, la pantalla no sirve: usa los botones de volumen.",
        Try::Scene(Scene::Underwater)
    ),
    topic!(
        "pro",
        Scenes,
        "🎯",
        "Escena Pro",
        "Para controlar todo tú: luz, enfoque, colores y más.",
        [
            "Elige Pro.",
            "Abajo sale un panel con pestañas (ISO, Vel., Enfoque…).",
            "Toca una pestaña y mueve la barra.",
            "La «A» regresa ese valor a automático.",
        ],
        "Pro es como manejar en manual en vez de automático. Si algo sale mal, toca «A» y vuelve a lo normal.",
        Try::Scene(Scene::Pro)
    ),
    // ------------------------------------------------------------------ Arriba (foto)
    topic!(
        "flash",
        PhotoTop,
        "⚡",
        "Flash",
        "Prende una luz al tomar la foto cuando hay poca luz.",
        [
            "Toca ⚡ (arriba a la izquierda).",
            "Cada toque cambia: no → A (automático) → sí → 🔦 (siempre prendida).",
            "La etiqueta chiquita te dice cuál está puesto.",
        ],
        "«no» = sin luz. «A» = la cámara decide. «sí» = siempre con luz. 🔦 = la luz se queda prendida.",
        Try::Photo
    ),
    topic!(
        "temporizador",
        PhotoTop,
        "⏱",
        "Temporizador",
        "Espera unos segundos antes de tomar la foto.",
        [
            "Toca ⏱ arriba.",
            "Cada toque cambia: 3 segundos, 10 segundos o apagado.",
            "Toca el círculo: sale una cuenta regresiva grande.",
            "Toca el círculo otra vez si quieres cancelar.",
        ],
        "Sirve para salir tú en la foto: aprietas, te acomodas y sonríes antes de que llegue a cero.",
        Try::Photo
    ),
    topic!(
        "cuadricula",
        PhotoTop,
        "⊞",
        "Cuadrícula",
        "Dibuja líneas sobre la imagen para acomodar mejor la foto. No salen en la foto.",
        [
            "Toca ⊞ arriba.",
            "Cada toque cambia el tipo: tercios, 4×4, áurea y apagada.",
            "Pon lo importante donde se cruzan las líneas.",
        ],
        "Las líneas son como una regla para que la foto quede derecha y bien acomodada.",
        Try::Photo
    ),
    topic!(
        "proporcion",
        PhotoTop,
        "📐",
        "Forma de la foto (4:3 o 16:9)",
        "Cambia la forma de la foto: 4:3 es más cuadrada y 16:9 es más alargada.",
        ["Toca «4:3» arriba.", "Cambia a 16:9.", "Tócalo otra vez para regresar a 4:3.",],
        "4:3 es como una hoja de cuaderno. 16:9 es como la pantalla de una tele.",
        Try::Photo
    ),
    topic!(
        "ajustes",
        PhotoTop,
        "⚙",
        "Ajustes",
        "Abre todas las opciones de la app.",
        [
            "Toca ⚙ (arriba a la derecha).",
            "Baja con el dedo para ver todo.",
            "Toca «← Volver» para regresar a la cámara.",
        ],
        "Es el cuarto de máquinas: ahí cambias las cosas que no usas a cada rato.",
        Try::Settings
    ),
    topic!(
        "ayuda",
        PhotoTop,
        "❓",
        "Ayuda y tutorial",
        "El botón ❓ (abajo a la derecha, junto a FOTO y VIDEO) abre este tutorial cuando quieras.",
        [
            "Toca ❓ para ver todos los temas.",
            "Si no sabes qué hace un botón, deja el dedo encima un segundo.",
            "Se abre la explicación de ese botón.",
        ],
        "Si algo no lo entiendes, mantén el dedo sobre el botón y la app te lo explica.",
        Try::Photo
    ),
    // ------------------------------------------------------------------ Arriba (video)
    topic!(
        "linterna",
        VideoTop,
        "🔦",
        "Linterna",
        "Prende la luz del celular mientras grabas.",
        ["En VIDEO, toca 🔦 (arriba a la izquierda).", "Se queda prendida hasta que la tocas otra vez.",],
        "Es una lámpara para grabar en lugares oscuros.",
        Try::Video
    ),
    topic!(
        "tipo_video",
        VideoTop,
        "🎞",
        "Tipo de video",
        "Elige video normal, timelapse (todo pasa rápido) o cámara lenta.",
        [
            "En VIDEO, toca el segundo botón de arriba (🎥).",
            "Cambia: 🎥 normal → 🎞 timelapse → 🐢 cámara lenta.",
            "En timelapse, la etiqueta (×10) dice cuántas veces más rápido.",
        ],
        "Timelapse hace que una hora pase en pocos minutos, como ver correr las nubes. Cámara lenta hace que todo vaya despacio.",
        Try::Video
    ),
    topic!(
        "resolucion",
        VideoTop,
        "📺",
        "Calidad del video (1080p, 4K)",
        "Elige qué tan detallado sale el video.",
        [
            "En VIDEO, toca «1080p 30» arriba.",
            "Cambia entre 1080p, 4K y 720p.",
            "En Ajustes eliges 30 o 60 cuadros por segundo.",
        ],
        "4K = más detalle pero ocupa más espacio. 1080p está bien para casi todo. 60 cuadros = el movimiento se ve más suave.",
        Try::Video
    ),
    topic!(
        "estabilizador",
        VideoTop,
        "✋",
        "Estabilizador",
        "Quita el temblor de tus manos en los videos.",
        [
            "En VIDEO, toca ✋ arriba.",
            "La letra dice el modo: no (apagado), E (estándar), S (súper estable), F (fijo).",
            "S se ve muy suave. F deja la imagen quieta, como si usaras un trípode.",
            "S y F miran la imagen y el giroscopio; la imagen se ve un poco más cerca.",
        ],
        "Es como si un brazo de robot sostuviera el celular sin temblar.",
        Try::Video
    ),
    topic!(
        "sonido",
        VideoTop,
        "🎤",
        "Sonido del video",
        "Graba o no el sonido del video.",
        [
            "En VIDEO, toca 🎤 arriba.",
            "🔇 = sin sonido.",
            "Mientras grabas, una barrita verde muestra qué tan fuerte se oye.",
        ],
        "🎤 = el video se escucha. 🔇 = el video es mudo.",
        Try::Video
    ),
    // ------------------------------------------------------------------ Derecha
    topic!(
        "contorno",
        Tools,
        "◎",
        "Contorno de enfoque",
        "Pinta de color los bordes que están nítidos (bien enfocados).",
        [
            "Toca ◎ a la derecha para prenderlo o apagarlo.",
            "Enfoca hasta que lo que quieres tenga contorno de color.",
            "En Ajustes puedes cambiar el color.",
        ],
        "Rayitas de color = se ve claro. Sin rayitas = está borroso. Las rayitas no salen en la foto.",
        Try::Scene(Scene::Insects)
    ),
    topic!(
        "enfoque_manual",
        Tools,
        "⌖",
        "Enfoque manual",
        "Tú eliges a qué distancia enfocar, con una barra.",
        [
            "Toca ⌖ a la derecha.",
            "Mueve la barra: ∞ (izquierda) es lejos; a la derecha es muy cerca.",
            "Mientras la mueves sale una lupa para ver si está claro.",
            "Toca «AF» para que vuelva a enfocar sola.",
        ],
        "Es como girar la ruedita de unos binoculares hasta ver claro.",
        Try::Scene(Scene::Macro)
    ),
    topic!(
        "hdr",
        Tools,
        "🌗",
        "HDR",
        "En Auto, junta 5 fotos para que el cielo no salga blanco y las sombras no salgan negras.",
        ["En Auto, toca HDR a la derecha (se pone dorado).", "Toma la foto y no te muevas un segundo.",],
        "Úsalo cuando hay mucho sol y mucha sombra a la vez, como en un cuarto con una ventana.",
        Try::Scene(Scene::Auto)
    ),
    topic!(
        "rafaga_insectos",
        Tools,
        "⚡",
        "Ráfaga en Insectos (×5)",
        "En Insectos, cuántas fotos toma con un solo toque.",
        ["En Insectos, toca ×5 a la derecha.", "Cambia: ×3, ×5, ×10 o ×1 (una sola)."],
        "Más fotos = más oportunidad de que una salga perfecta.",
        Try::Scene(Scene::Insects)
    ),
    topic!(
        "apilar",
        Tools,
        "📚",
        "Apilar enfoque",
        "En Macro y Plantas toma 8 fotos, de cerca a lejos, y las junta para que TODO salga nítido.",
        [
            "En Macro o Plantas, toca 📚 a la derecha.",
            "Enfoca lo más importante.",
            "Toca el círculo y no muevas el celular hasta que termine.",
        ],
        "De muy cerca solo una parte sale clara. Esto toma varias fotos y se queda con lo claro de cada una.",
        Try::Scene(Scene::Macro)
    ),
    topic!(
        "raw",
        Tools,
        "🗋",
        "RAW (DNG)",
        "Además de la foto normal, guarda un archivo RAW para editar después.",
        ["En Pro, toca RAW a la derecha.", "Cada foto guarda un archivo .jpg y uno .dng."],
        "El RAW es la foto «sin cocinar»: sirve para editarla en apps como Lightroom. Pesa mucho más.",
        Try::Scene(Scene::Pro)
    ),
    topic!(
        "horquillado",
        Tools,
        "🔆",
        "Horquillado (AEB)",
        "En Pro toma 3 o 5 fotos: unas más oscuras, una normal y otras más claras.",
        [
            "En Pro, toca AEB a la derecha.",
            "Elige ±3 o ±5.",
            "Toma la foto y luego quédate con la que más te guste.",
        ],
        "Es tomar la misma foto con distinta luz para no fallar.",
        Try::Scene(Scene::Pro)
    ),
    topic!(
        "intervalometro",
        Tools,
        "⏳",
        "Intervalómetro",
        "Toma fotos solo, cada cierto tiempo (por ejemplo, una cada 5 segundos).",
        [
            "Apoya el celular en algo firme.",
            "Toca ⏳ a la derecha para empezar.",
            "Arriba ves cuántas lleva y cuánto falta para la siguiente.",
            "Toca ■ o el círculo blanco para parar.",
        ],
        "La cámara toma fotos sola, como una alarma que en vez de sonar toma fotos.",
        Try::Photo
    ),
    // ------------------------------------------------------------------ Pro
    topic!(
        "pro_iso",
        Pro,
        "🎯",
        "ISO",
        "Qué tan sensible es la cámara a la luz.",
        [
            "En Pro, toca la pestaña ISO.",
            "Mueve la barra a la derecha: más clara, pero con más puntitos (grano).",
            "Toca «A» para que vuelva a automático.",
        ],
        "ISO alto = ves en la oscuridad pero con «arena». ISO bajo = foto limpia, pero necesita luz.",
        Try::Pro(ProTab::Iso)
    ),
    topic!(
        "pro_velocidad",
        Pro,
        "⏱",
        "Velocidad",
        "Cuánto tiempo se abre la cámara para tomar la foto.",
        [
            "En Pro, toca la pestaña Vel.",
            "1/1000 = muy rápido: congela el movimiento.",
            "1/10 o más = lento: entra más luz, pero lo que se mueve sale borroso.",
            "Toca «A» para automático.",
        ],
        "Rápido = sale congelado como estatua. Lento = entra más luz, pero si algo se mueve sale borroso.",
        Try::Pro(ProTab::Shutter)
    ),
    topic!(
        "pro_enfoque",
        Pro,
        "⌖",
        "Enfoque (Pro)",
        "Enfocar a mano a la distancia que quieras.",
        [
            "En Pro, toca la pestaña Enfoque.",
            "Mueve la barra hasta que lo importante tenga contorno de color.",
            "Toca «AF» para que vuelva a enfocar sola.",
        ],
        "Igual que la barra ⌖: tú decides qué se ve claro.",
        Try::Pro(ProTab::Focus)
    ),
    topic!(
        "pro_balance",
        Pro,
        "🌈",
        "Balance de blancos",
        "Corrige los colores según la luz: sol, nublado, foco…",
        [
            "En Pro, toca la pestaña Balance.",
            "Elige ☀ Sol, ☁ Nublado, Sombra, Foco o Lámpara.",
            "O mueve la barra de grados K: menos K = más azul; más K = más naranja.",
        ],
        "Si la foto sale muy amarilla o muy azul, aquí la arreglas. «Auto» casi siempre funciona bien.",
        Try::Pro(ProTab::Balance)
    ),
    topic!(
        "pro_ev",
        Pro,
        "☀",
        "EV (luz de la foto)",
        "Más luz o menos luz en toda la foto.",
        ["En Pro, toca la pestaña EV.", "Derecha = más clara. Izquierda = más oscura."],
        "Es la perilla de la luz de toda la foto.",
        Try::Pro(ProTab::Ev)
    ),
    topic!(
        "pro_perfil",
        Pro,
        "🎨",
        "Perfil de color",
        "El estilo de los colores: Normal, Vivo o Plano.",
        [
            "En Pro, toca la pestaña Perfil.",
            "Vivo = colores más fuertes.",
            "Plano = colores suaves, para editar después.",
        ],
        "Es como un filtro, pero antes de tomar la foto. Si no sabes cuál, deja Normal.",
        Try::Pro(ProTab::Profile)
    ),
    topic!(
        "pro_mas",
        Pro,
        "💼",
        "Pestaña «Más»",
        "Opciones extra: RAW, ráfaga al mantener, horquillado e intervalómetro.",
        [
            "En Pro, toca la pestaña Más.",
            "Marca o desmarca cada opción.",
            "En ⏳ eliges cada cuánto y cuántas fotos; luego toca «▶ Iniciar».",
        ],
        "Es la caja de herramientas especiales del modo Pro.",
        Try::Pro(ProTab::More)
    ),
    // ------------------------------------------------------------------ Pantalla
    topic!(
        "datos",
        Screen,
        "🔢",
        "Los números de abajo (ISO, 1/50…)",
        "Abajo de la imagen ves números: ISO, velocidad, f/ y, de cerca, la distancia de enfoque.",
        [
            "Míralos mientras apuntas.",
            "Si la velocidad es lenta (1/15 o menos), sostén el celular muy firme.",
        ],
        "Son como el tablero de un carro: te dicen qué está haciendo la cámara.",
        Try::Photo
    ),
    topic!(
        "nivel",
        Screen,
        "➖",
        "Nivel del horizonte",
        "Una línea en medio que te ayuda a poner el celular derecho.",
        ["Gira el celular poco a poco.", "Cuando la línea se pone dorada, está derecho."],
        "Es como el nivel de burbuja que usan los albañiles para que todo quede derecho.",
        Try::Photo
    ),
    topic!(
        "histograma",
        Screen,
        "📊",
        "Histograma",
        "Una gráfica pequeña de la luz (se prende en Ajustes).",
        [
            "Prende «Histograma» en Ajustes ▸ Ayudas en pantalla.",
            "Barras a la izquierda = partes oscuras.",
            "Barras a la derecha = partes claras.",
        ],
        "Si todo está pegado a la derecha, la foto está muy clara. Si está pegado a la izquierda, muy oscura.",
        Try::Settings
    ),
    topic!(
        "cebra",
        Screen,
        "🐴",
        "Cebra",
        "Rayas sobre las partes demasiado claras (quemadas).",
        [
            "Prende «Cebra» en Ajustes ▸ Ayudas en pantalla.",
            "Si ves rayas, baja la luz (☀ hacia la izquierda).",
        ],
        "Las rayas te avisan: «aquí ya es blanco puro y se perdió el detalle». No salen en la foto.",
        Try::Settings
    ),
    topic!(
        "procesando",
        Screen,
        "⏳",
        "El círculo de avance",
        "Cuando una escena junta varias fotos, en medio sale un círculo que se va llenando.",
        ["Cuando lo veas, no muevas el celular.", "Al terminar dice «Foto lista»."],
        "La cámara está juntando las fotos; espera un poquito sin moverte.",
        Try::Scene(Scene::Night)
    ),
    // ------------------------------------------------------------------ Ajustes
    topic!(
        "ajustes_foto",
        Settings,
        "📷",
        "Ajustes de foto",
        "Calidad, tamaño de la foto, sonido y vibración al disparar.",
        [
            "Abre ⚙ Ajustes.",
            "En la parte FOTO cambia lo que quieras.",
            "Resolución «Máxima» = fotos más grandes que ocupan más espacio.",
        ],
        "Ahí decides si las fotos tienen más detalle (y pesan más) o menos (y ahorran espacio).",
        Try::Settings
    ),
    topic!(
        "ajustes_video",
        Settings,
        "🎥",
        "Ajustes de video",
        "Calidad del video, HEVC, sonido y velocidad del timelapse.",
        [
            "Abre ⚙ Ajustes y baja a VIDEO.",
            "HEVC = videos que ocupan menos espacio.",
            "Calidad Alta o Máxima = más detalle, más espacio.",
        ],
        "Mientras más calidad, más bonito se ve, pero ocupa más memoria.",
        Try::Settings
    ),
    topic!(
        "actualizaciones",
        Settings,
        "🔃",
        "Actualizaciones",
        "La app busca versiones nuevas sola y se puede actualizar sin perder tus fotos.",
        [
            "Abre ⚙ Ajustes ▸ Actualizaciones.",
            "Toca «Buscar ahora».",
            "Si hay una versión nueva, toca «Descargar e instalar».",
        ],
        "Es como cuando tu celular se actualiza: la app se mejora y tus fotos se quedan igual.",
        Try::Settings
    ),
    topic!(
        "diagnostico",
        Settings,
        "🔧",
        "Diagnóstico y autoprueba",
        "La app se revisa sola: toma fotos y videos con cada escena y dice qué funcionó.",
        [
            "Abre ⚙ Ajustes ▸ 🔧 Diagnóstico.",
            "Toca «Iniciar autoprueba» y deja el celular quieto unos 2 minutos.",
            "Al final ves ✔ (bien) o ✖ (falló).",
        ],
        "Es como ir al doctor a que te revise. Si algo sale ✖, toma captura y mándala.",
        Try::Diagnostics
    ),
];

pub fn index_of(id: &str) -> Option<usize> {
    TOPICS.iter().position(|t| t.id == id)
}

/// Tema de ayuda de un botón de la cámara (al dejar el dedo encima).
pub fn topic_for_widget(widget: &str) -> Option<&'static str> {
    Some(match widget {
        "flash" => "flash",
        "timer" => "temporizador",
        "grid" => "cuadricula",
        "proporcion" => "proporcion",
        "ajustes" => "ajustes",
        "ayuda" => "ayuda",
        "linterna" => "linterna",
        "tipo_video" => "tipo_video",
        "res" => "resolucion",
        "estabilizador" => "estabilizador",
        "audio" => "sonido",
        "pausa" => "pausa",
        "girar" => "girar",
        "galeria" => "galeria",
        "t_contorno" => "contorno",
        "t_enfoque" => "enfoque_manual",
        "t_hdr" => "hdr",
        "t_rafaga" => "rafaga_insectos",
        "t_apilar" => "apilar",
        "t_raw" => "raw",
        "t_aeb" => "horquillado",
        "t_intervalo" => "intervalometro",
        "barra_enfoque" => "enfoque_manual",
        "zoom" => "zoom",
        "zoom_macro" => "macro_lente",
        "foto" => "foto",
        "video" => "video",
        _ => return None,
    })
}

pub fn topic_for_scene(s: Scene) -> &'static str {
    match s {
        Scene::Auto => "auto",
        Scene::Insects => "insectos",
        Scene::Macro => "macro",
        Scene::Plants => "plantas",
        Scene::Moon => "luna",
        Scene::Sunset => "atardecer",
        Scene::Night => "anochecer",
        Scene::Underwater => "acuatico",
        Scene::Pro => "pro",
    }
}

/// Texto para leer en voz alta.
pub fn speech(t: &Topic, simple: bool) -> String {
    if simple {
        return format!("{}. Dicho más fácil: {}", t.title, t.simple);
    }
    let mut s = format!("{}. {} Cómo se usa: ", t.title, t.what);
    for (i, step) in t.steps.iter().enumerate() {
        s.push_str(&format!("Paso {}: {} ", i + 1, step));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_topic_is_complete_and_unique() {
        let mut ids = std::collections::HashSet::new();
        for t in TOPICS {
            assert!(ids.insert(t.id), "tema repetido: {}", t.id);
            assert!(!t.title.is_empty() && !t.what.is_empty() && !t.simple.is_empty(), "{}", t.id);
            assert!(!t.steps.is_empty() && t.steps.len() <= 5, "{}: pasos", t.id);
            // Frases cortas: fáciles de leer despacio.
            for s in t.steps {
                assert!(s.chars().count() <= 120, "{}: paso largo: {s}", t.id);
            }
            assert!(t.what.chars().count() <= 140, "{}: «qué es» largo", t.id);
            assert!(t.simple.chars().count() <= 170, "{}: explicación fácil larga", t.id);
            assert_ne!(t.what, t.simple, "{}: la segunda explicación debe ser distinta", t.id);
        }
        for g in Group::ALL {
            assert!(TOPICS.iter().any(|t| t.group == g), "grupo vacío: {:?}", g);
        }
    }

    #[test]
    fn every_button_and_scene_has_help() {
        for w in [
            "flash",
            "timer",
            "grid",
            "proporcion",
            "ajustes",
            "ayuda",
            "linterna",
            "tipo_video",
            "res",
            "estabilizador",
            "audio",
            "pausa",
            "girar",
            "galeria",
            "t_contorno",
            "t_enfoque",
            "t_hdr",
            "t_rafaga",
            "t_apilar",
            "t_raw",
            "t_aeb",
            "t_intervalo",
            "barra_enfoque",
            "zoom",
            "zoom_macro",
            "foto",
            "video",
        ] {
            let id = topic_for_widget(w).unwrap_or_else(|| panic!("sin ayuda: {w}"));
            assert!(index_of(id).is_some(), "{w} → {id} no existe");
        }
        for s in Scene::ALL {
            assert!(index_of(topic_for_scene(s)).is_some(), "{s:?}");
        }
        for id in [
            "pro_iso",
            "pro_velocidad",
            "pro_enfoque",
            "pro_balance",
            "pro_ev",
            "pro_perfil",
            "pro_mas",
            "ajustes_foto",
            "ajustes_video",
            "actualizaciones",
            "diagnostico",
            "nivel",
            "disparo_estable",
        ] {
            assert!(index_of(id).is_some(), "{id}");
        }
    }

    #[test]
    fn speech_reads_all_steps() {
        let t = &TOPICS[0];
        let s = speech(t, false);
        for step in t.steps {
            assert!(s.contains(step));
        }
        assert!(speech(t, true).contains(t.simple));
    }
}
