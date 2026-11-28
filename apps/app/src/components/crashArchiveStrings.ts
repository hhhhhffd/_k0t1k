export const crashArchiveStrings = {
  en: {
    title: 'Crash archive', loading: 'Loading archive…', empty: 'No archived crashes yet.', retry: 'Try again',
    select: 'Select a crash to view its report and log.', report: 'Crash report', log: 'Game log',
    noReport: 'No crash report was saved.', noLog: 'No log was saved.', noProvenLog: 'Found report without a proven session log.', truncated: 'This content was truncated when saved.',
    findOld: 'Find old reports', importing: 'Searching…', imported: 'Imported', skipped: 'Skipped', importErrors: 'Errors', unknownExit: 'Exit status unknown',
    copy: 'Copy', copied: 'Copied', copyError: 'Could not copy',
    live: 'Recent live crashes', refresh: 'Refresh', search: 'Search by instance name', noResults: 'No matching crashes.', linkedLog: 'Session log linked', unlinkedLog: 'No verified session log',
  },
  ru: {
    title: 'Архив вылетов', loading: 'Загрузка архива…', empty: 'Сохранённых вылетов пока нет.', retry: 'Повторить',
    select: 'Выберите вылет, чтобы посмотреть отчёт и журнал.', report: 'Отчёт о вылете', log: 'Журнал игры',
    noReport: 'Отчёт о вылете не сохранён.', noLog: 'Журнал не сохранён.', noProvenLog: 'Найденный отчёт без подтверждённого журнала сессии.', truncated: 'Содержимое было сокращено при сохранении.',
    findOld: 'Найти старые отчёты', importing: 'Поиск…', imported: 'Импортировано', skipped: 'Пропущено', importErrors: 'Ошибки', unknownExit: 'Код завершения неизвестен',
    copy: 'Копировать', copied: 'Скопировано', copyError: 'Не удалось скопировать',
    live: 'Недавние вылеты текущего запуска', refresh: 'Обновить', search: 'Поиск по названию сборки', noResults: 'Вылеты не найдены.', linkedLog: 'Журнал сессии привязан', unlinkedLog: 'Нет подтверждённого журнала сессии',
  },
} as const
