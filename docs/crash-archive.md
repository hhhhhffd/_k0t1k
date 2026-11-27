# Local crash archive

The launcher captures each launch's own stdout, stderr and launcher messages separately, and saves a snapshot when it observes an unexpected game exit. Archive records live in `crash-archive` under the launcher data directory and survive launcher restarts and removal of the in-memory session. Existing records are not automatically deleted or uploaded. Logs and reports may contain personal information; treat the archive as sensitive data. Registered session credentials are masked. AI analysis and log uploads require an explicit user action.

Each archive record has a unique ID independent of the session ID. The log is limited to 8 MiB, the report to 4 MiB; the API exposes truncation flags. Logs beyond the limit are not retained. Failed disk writes are logged and the crash event has no archive ID.

A Minecraft report is included when the session's output names a unique fresh regular report directly inside its own `crash-reports` directory. A JVM `hs_err_pid` report is included only when its PID matches the directly launched game process and its modification time is not earlier than the process launch. Reports that cannot be attributed are omitted rather than mixed between concurrent sessions. A missing report does not prevent the log from being archived.

This covers crashes observed by the original running launcher. A Windows game reconnected after a launcher restart is only monitored for termination: its output and exit status cannot currently be recovered, so its subsequent crash cannot be identified and archived by this mechanism. An abrupt launcher termination can leave an unfinished temporary capture file in the archive directory.
