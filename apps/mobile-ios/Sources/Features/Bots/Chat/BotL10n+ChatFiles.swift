import Foundation

/// Bot Home Files copy.
extension BotL10n {
    static func chatFilesAll(_ l: Locale) -> String {
        text(
            l, en: "All", de: "Alle", es: "Todo", fr: "Tout", ja: "すべて", ko: "전체", ptBR: "Tudo", ru: "Все", zh: "全部"
        )
    }

    static func chatFilesMedia(_ l: Locale) -> String {
        text(
            l, en: "Media", de: "Medien", es: "Multimedia", fr: "Médias", ja: "メディア", ko: "미디어", ptBR: "Mídia", ru: "Медиа",
            zh: "媒体"
        )
    }

    static func chatFilesFiles(_ l: Locale) -> String {
        text(
            l, en: "Files", de: "Dateien", es: "Archivos", fr: "Fichiers", ja: "ファイル", ko: "파일", ptBR: "Arquivos",
            ru: "Файлы", zh: "文件"
        )
    }

    static func chatFilesToday(_ l: Locale) -> String {
        text(
            l, en: "Today", de: "Heute", es: "Hoy", fr: "Aujourd’hui", ja: "今日", ko: "오늘", ptBR: "Hoje", ru: "Сегодня",
            zh: "今天"
        )
    }

    static func chatFilesThisWeek(_ l: Locale) -> String {
        text(
            l, en: "This week", de: "Diese Woche", es: "Esta semana", fr: "Cette semaine", ja: "今週", ko: "이번 주",
            ptBR: "Esta semana", ru: "На этой неделе", zh: "本周"
        )
    }

    static func chatFilesOlder(_ l: Locale) -> String {
        text(
            l, en: "Older", de: "Älter", es: "Anteriores", fr: "Plus anciens", ja: "それ以前", ko: "이전", ptBR: "Anteriores",
            ru: "Ранее", zh: "更早"
        )
    }

    static func chatFileImage(_ l: Locale) -> String {
        text(
            l, en: "Image", de: "Bild", es: "Imagen", fr: "Image", ja: "画像", ko: "이미지", ptBR: "Imagem", ru: "Изображение",
            zh: "图片"
        )
    }

    static func chatFileVideo(_ l: Locale) -> String {
        text(
            l, en: "Video", de: "Video", es: "Vídeo", fr: "Vidéo", ja: "動画", ko: "동영상", ptBR: "Vídeo", ru: "Видео", zh: "视频"
        )
    }

    static func chatFileAudio(_ l: Locale) -> String {
        text(
            l, en: "Audio", de: "Audio", es: "Audio", fr: "Audio", ja: "音声", ko: "오디오", ptBR: "Áudio", ru: "Аудио", zh: "音频"
        )
    }

    static func chatFileCode(_ l: Locale) -> String {
        text(
            l, en: "Code", de: "Code", es: "Código", fr: "Code", ja: "コード", ko: "코드", ptBR: "Código", ru: "Код", zh: "代码"
        )
    }

    static func chatFileDocument(_ l: Locale) -> String {
        text(
            l, en: "Document", de: "Dokument", es: "Documento", fr: "Document", ja: "ドキュメント", ko: "문서", ptBR: "Documento",
            ru: "Документ", zh: "文档"
        )
    }

    static func chatFileGeneric(_ l: Locale) -> String {
        text(
            l, en: "File", de: "Datei", es: "Archivo", fr: "Fichier", ja: "ファイル", ko: "파일", ptBR: "Arquivo", ru: "Файл",
            zh: "文件"
        )
    }

    static func chatFilesOffline(_ botName: String, _ l: Locale) -> String {
        text(
            l, en: "Files are unavailable while \(botName) is offline.",
            de: "Dateien sind nicht verfügbar, solange \(botName) offline ist.",
            es: "Los archivos no están disponibles mientras \(botName) está sin conexión.",
            fr: "Les fichiers sont indisponibles tant que \(botName) est hors ligne.",
            ja: "\(botName) がオフラインの間はファイルを利用できません。", ko: "\(botName)이(가) 오프라인이라 파일을 볼 수 없습니다.",
            ptBR: "Os arquivos ficam indisponíveis enquanto \(botName) está offline.",
            ru: "Файлы недоступны, пока \(botName) не в сети.", zh: "\(botName) 离线时无法查看文件。"
        )
    }

    static func chatFilesNeedNewerServer(_ l: Locale) -> String {
        text(
            l, en: "Files need a newer GOAT server.", de: "Für Dateien ist ein neuerer GOAT-Server nötig.",
            es: "Los archivos requieren un servidor GOAT más reciente.",
            fr: "Les fichiers nécessitent un serveur GOAT plus récent.", ja: "ファイル機能には新しい GOAT サーバーが必要です。",
            ko: "파일 기능은 최신 GOAT 서버가 필요합니다.", ptBR: "Os arquivos exigem um servidor GOAT mais recente.",
            ru: "Для файлов нужен более новый сервер GOAT.", zh: "文件功能需要更新版本的 GOAT 服务器。"
        )
    }

    static func chatFilesLoading(_ l: Locale) -> String {
        text(
            l, en: "Loading files…", de: "Dateien werden geladen…", es: "Cargando archivos…", fr: "Chargement des fichiers…",
            ja: "ファイルを読み込み中…", ko: "파일 불러오는 중…", ptBR: "Carregando arquivos…", ru: "Загрузка файлов…", zh: "正在加载文件…"
        )
    }

    static func chatFilesLoadFailed(_ l: Locale) -> String {
        text(
            l, en: "Couldn't load files.", de: "Dateien konnten nicht geladen werden.",
            es: "No se pudieron cargar los archivos.", fr: "Impossible de charger les fichiers.", ja: "ファイルを読み込めませんでした。",
            ko: "파일을 불러오지 못했습니다.", ptBR: "Não foi possível carregar os arquivos.", ru: "Не удалось загрузить файлы.",
            zh: "无法加载文件。"
        )
    }

    static func chatFilesEmpty(_ l: Locale) -> String {
        text(
            l, en: "No files yet", de: "Noch keine Dateien", es: "Aún no hay archivos", fr: "Aucun fichier pour l’instant",
            ja: "ファイルはまだありません", ko: "아직 파일이 없습니다", ptBR: "Ainda não há arquivos", ru: "Файлов пока нет", zh: "暂无文件"
        )
    }

    static func chatFilesEmptyHint(_ botName: String, _ l: Locale) -> String {
        text(
            l, en: "Files \(botName) saves will appear here.", de: "Von \(botName) gespeicherte Dateien erscheinen hier.",
            es: "Aquí aparecerán los archivos que guarde \(botName).",
            fr: "Les fichiers enregistrés par \(botName) apparaîtront ici.", ja: "\(botName) が保存したファイルがここに表示されます。",
            ko: "\(botName)이(가) 저장한 파일이 여기에 표시됩니다.", ptBR: "Os arquivos que \(botName) salvar aparecerão aqui.",
            ru: "Здесь появятся файлы, сохранённые \(botName).", zh: "\(botName) 保存的文件会显示在这里。"
        )
    }

    static func chatFilesTruncated(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "Showing the newest \(count) files only. Older files aren't listed.",
            de: "Nur die neuesten Dateien werden angezeigt: \(count). Ältere sind nicht aufgeführt.",
            es: "Solo se muestran los archivos más recientes: \(count). Los anteriores no aparecen.",
            fr: "Seuls les fichiers les plus récents sont affichés : \(count). Les plus anciens ne sont pas listés.",
            ja: "最新の \(count) 件のみ表示しています。古いファイルは一覧にありません。", ko: "최신 파일 \(count)개만 표시됩니다.",
            ptBR: "Somente os arquivos mais recentes são exibidos: \(count). Os anteriores não aparecem.",
            ru: "Показаны только новейшие файлы: \(count). Более старые не перечислены.",
            zh: "仅显示最新的 \(count) 个文件，不列出更早的文件。"
        )
    }

    static func chatFilesNoneOfKind(_ l: Locale) -> String {
        text(
            l, en: "No files of this kind yet.", de: "Noch keine Dateien dieser Art.",
            es: "Aún no hay archivos de este tipo.", fr: "Aucun fichier de ce type pour l’instant.",
            ja: "この種類のファイルはまだありません。", ko: "이 유형의 파일이 아직 없습니다.", ptBR: "Ainda não há arquivos deste tipo.",
            ru: "Файлов этого типа пока нет.", zh: "暂无此类文件。"
        )
    }

    static func chatFilesNoMatch(_ query: String, _ l: Locale) -> String {
        text(
            l, en: "No files match “\(query)”.", de: "Keine Dateien passen zu „\(query)“.",
            es: "Ningún archivo coincide con «\(query)».", fr: "Aucun fichier ne correspond à « \(query) ».",
            ja: "「\(query)」に一致するファイルはありません。", ko: "“\(query)”와 일치하는 파일이 없습니다.",
            ptBR: "Nenhum arquivo corresponde a “\(query)”.", ru: "Нет файлов по запросу «\(query)».",
            zh: "没有与“\(query)”匹配的文件。"
        )
    }

    static func chatFilesShowMore(_ count: Int, _ l: Locale) -> String {
        text(
            l, en: "Show more (\(count))", de: "Mehr anzeigen (\(count))", es: "Mostrar más (\(count))",
            fr: "Afficher plus (\(count))", ja: "さらに表示 (\(count))", ko: "더 보기 (\(count))", ptBR: "Mostrar mais (\(count))",
            ru: "Показать ещё (\(count))", zh: "显示更多 (\(count))"
        )
    }

    static func chatFilesScope(_ l: Locale) -> String {
        text(
            l, en: "Files every bot saved on this computer. They aren't kept apart per bot.",
            de: "Dateien, die alle Bots auf diesem Computer gespeichert haben. Sie werden nicht nach Bot getrennt.",
            es: "Archivos guardados por todos los bots en este equipo. No se separan por bot.",
            fr: "Fichiers enregistrés par tous les bots sur cet ordinateur. Ils ne sont pas séparés par bot.",
            ja: "このコンピューター上のすべてのボットが保存したファイルです。ボットごとには分けられていません。", ko: "이 컴퓨터의 모든 봇이 저장한 파일입니다.",
            ptBR: "Arquivos salvos por todos os bots neste computador. Eles não são separados por bot.",
            ru: "Файлы, сохранённые всеми ботами на этом компьютере. По ботам они не разделяются.",
            zh: "这台电脑上所有机器人保存的文件，不按机器人区分。"
        )
    }

    static func chatFilesSearch(_ l: Locale) -> String {
        text(
            l, en: "Search files", de: "Dateien suchen", es: "Buscar archivos", fr: "Rechercher des fichiers", ja: "ファイルを検索",
            ko: "파일 검색", ptBR: "Buscar arquivos", ru: "Поиск файлов", zh: "搜索文件"
        )
    }

    static func chatFilesClearSearch(_ l: Locale) -> String {
        text(
            l, en: "Clear search", de: "Suche löschen", es: "Borrar búsqueda", fr: "Effacer la recherche", ja: "検索を消去",
            ko: "검색 지우기", ptBR: "Limpar busca", ru: "Очистить поиск", zh: "清除搜索"
        )
    }

    static func chatFileOpenArtifact(_ l: Locale) -> String {
        text(
            l, en: "Open Artifact", de: "Artefakt öffnen", es: "Abrir artefacto", fr: "Ouvrir l’artefact", ja: "アーティファクトを開く",
            ko: "아티팩트 열기", ptBR: "Abrir artefato", ru: "Открыть артефакт", zh: "打开制品"
        )
    }

    static func chatFilePreviewLoading(_ l: Locale) -> String {
        text(
            l, en: "Loading preview…", de: "Vorschau wird geladen…", es: "Cargando vista previa…",
            fr: "Chargement de l’aperçu…", ja: "プレビューを読み込み中…", ko: "미리보기 불러오는 중…", ptBR: "Carregando prévia…",
            ru: "Загрузка предпросмотра…", zh: "正在加载预览…"
        )
    }

    static func chatFilePreviewTruncated(_ l: Locale) -> String {
        text(
            l, en: "Preview truncated.", de: "Vorschau gekürzt.", es: "Vista previa recortada.", fr: "Aperçu tronqué.",
            ja: "プレビューは一部のみです。", ko: "일부 내용만 미리보기로 표시됩니다.", ptBR: "Prévia cortada.", ru: "Предпросмотр сокращён.",
            zh: "预览已截断。"
        )
    }

    static func chatFilePreviewClose(_ l: Locale) -> String {
        text(
            l, en: "Close", de: "Schließen", es: "Cerrar", fr: "Fermer", ja: "閉じる", ko: "닫기", ptBR: "Fechar", ru: "Закрыть",
            zh: "关闭"
        )
    }

    static func chatFileImageDecodeFailed(_ l: Locale) -> String {
        text(
            l, en: "Could not decode image preview.", de: "Die Bildvorschau konnte nicht dekodiert werden.",
            es: "No se pudo decodificar la vista previa de la imagen.", fr: "Impossible de décoder l’aperçu de l’image.",
            ja: "画像のプレビューを表示できませんでした。", ko: "이미지를 디코딩할 수 없습니다.", ptBR: "Não foi possível decodificar a prévia da imagem.",
            ru: "Не удалось декодировать изображение.", zh: "无法解码图片预览。"
        )
    }

    static func chatFileImagePreview(_ bytes: Int, _ l: Locale) -> String {
        text(
            l, en: "Image preview (\(bytes) bytes)", de: "Bildvorschau (\(bytes) Byte)",
            es: "Vista previa de imagen (\(bytes) bytes)", fr: "Aperçu de l’image (\(bytes) octets)",
            ja: "画像プレビュー (\(bytes) バイト)", ko: "이미지 미리보기 (\(bytes) bytes)", ptBR: "Prévia da imagem (\(bytes) bytes)",
            ru: "Предпросмотр изображения (байт: \(bytes))", zh: "图片预览（\(bytes) 字节）"
        )
    }
}
