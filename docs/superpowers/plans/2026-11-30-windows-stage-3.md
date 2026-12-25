# Magpie Plus — תכנית ביצוע עתידית ל־Windows ול־Stage 3

**מטרה** — לשלב את תיקון האריזה, לסגור את תנאי ה־draft, לאמת פיילוט Windows ולייצב מועמד Stage 3 בהיקפים שניתנים לסקירה עצמאית.

**ארכיטקטורה** — הפרדת job הבנייה מ־job בעל הרשאת פרסום. ממשקי האפליקציה עוברים מ־React דרך Tauri IPC אל Rust, SQLite ומנועי OCR/ONNX. שמירת פרופיל וגרסת מרחב וקטורים הן תנאי תאימות בין גרסאות.

**טכנולוגיה** — Windows 11 x64, GitHub Actions, PowerShell, NSIS, WebView2, Rust, pnpm, Tauri 2, SQLite ו־ONNX Runtime.

**מפרט** — [חוזה ותנאי קבלה](../specs/2026-11-30-windows-stage-3.md). [ראיות ו־IDs](../../../findings.md).

## גבולות ושערים

כל תיבות הסימון מתייחסות לעבודות עתידיות. בעל ביצוע אחד. קודם אישור ממוקד לכל שלב ביצוע. שינוי hosted, commit/push, מיזוג, CI, התקנה, תג, draft ופרסום טעונים הרשאה מפורשת לפעולה. אין לגעת בעץ Stage 3 המלוכלך. רק מקורות מאושרים ומועמד מבודד, VM וקורפוס סינתטיים. עלות אפס. אין להפעיל שלב יישום מכוח המסמך.

תלות עיקרית: **A → B → draft עתידי**. **A → C** לפיילוט תוצרי CI. **A → D**, עם שימוש חוזר במטריצת הבדיקה של C. פרסום עתידי של Stage 3 דורש B, קבלת Windows חוזרת על המועמד מ־D ותוצאות פיילוט רלוונטיות. אין צורך להמתין ל־Stage 3 כדי לשלב את PR #2.

## A · PR #2 כפי שהוא

- [ ] בהינתן אישור מיזוג, לבדוק דרך T3 ש־head הוא `1c58697618806bd46ed82c1f6904f040a158d619`, ביחס לבסיס שנבדק `fcfd8bfa5c3574a8b0acd9bba21733a7582d8978`. אם refs השתנו, לסקור diff ובדיקות חדשות לפני החלטה. לשמור אסמכתאות לשני ה־runs הקיימים, בלי לשחזר build זהה.
- [ ] לוודא שהשינוי הקיים מוגבל ל־`.github/workflows/ci.yml`, `.github/workflows/release.yml`, `scripts/package-windows-artifacts.ps1`. נקודת הממשק היא `draft_windows_release` עם ברירת מחדל false.
- [ ] לאחר פעולה מאושרת, לאמת את יעד `main`, מצב ה־PR והעדר draft. קבלה לפי ה־head המאושר והבדיקות הקיימות. במקרה של רגרסיה, לתכנן revert ממוקד ל־PR ובינתיים להחזיק draft כבוי.

## B · הקשחת draft ו־CI

### B1 · הרשאות והצמדות (R1, R2, R4)

- [ ] לכתוב בדיקת מבנה ל־`.github/workflows/ci.yml` ול־`.github/workflows/release.yml` באמצעות parser שכבר זמין בסביבת העבודה או assertion ממוקד. הבדיקה דורשת `contents: read` ל־Windows CI, `persist-credentials: false` ב־checkout, SHA מלא ב־`uses` בשרשרת Windows וכתיבה רק ב־`windows-draft`. בבסיס לפחות CI ו־pins נכשלים.
- [ ] לבצע שינוי ממוקד בשני קובצי YAML ולצרף הערת גרסה לכל pin. לאמת SHA מול release/commit של upstream ו־advisories בעת הבחירה. שני מועמדים נרשמו ב־R2. לסקור בנפרד restore/save של cache בין PR, main ותג ולהחמיר רק אם נמצא מעבר אמון.
- [ ] להריץ את אותן assertions, להשוות permissions והפניות לפעולות ואז, בהרשאה נפרדת, לאמת בהפעלה אחת של המסלול ששונה. חזרה ל־SHA מוכר שעבר, ו־draft נשאר כבוי במקרה של כשל.

### B2 · חוזה תוצרי draft (R3, R6)

- [ ] להוסיף harness סינתטי מתוכנן ב־`scripts/tests/windows-draft-assets.sh`, עם `gh` מדומה. להגדיר במבחן את הקלט ל־validator המוצע `scripts/verify-windows-draft-assets.sh <artifact-dir> <version> <build-sha> <resolved-tag-sha>`. exit 0 רק עם `magpie-plus_<version>_x64-setup.exe`, `magpie-plus_<version>_x64-portable.zip`, `SHA256SUMS.txt`, שני hashes ושני שמות ייחודיים ומדויקים ו־SHA תואמים. לבדוק קובץ חסר/נוסף, שם כפול, hash שגוי, נתיב אחר ו־SHA שונה. draft קיים חייב להיכשל בלי overwrite. לפני שינוי, הבדיקות החדשות נכשלות על validator חסר או על החוזה הקיים.
- [ ] ב־`release.yml` להעביר מ־`jobs.windows.outputs` גרסה ו־SHA של מקור שנבנה ולהשוות ליעד התג בעת הפרסום, כולל annotated tag שמצביע לקומיט. להפעיל validator ולהעלות רק שלושה נתיבים מפורשים. אם צריך checkout ב־job המפרסם, להגביל אותו בפועל ולהשתמש במקור המוצמד עם credentials כבויים. לשמר בדיקות החבילה הקיימות מ־PowerShell. הערות draft יציינו תג, SHA וקישור להרצה, עם checksums כתוצר.
- [ ] להריץ `bash scripts/tests/windows-draft-assets.sh` בסביבת Linux מתאימה, עם fixture ובלי GitHub אמיתי, ולאמת שכל rejection קורה לפני קריאה ל־`gh release create`. לוודא שהמסלול הרגיל עם draft כבוי עדיין מייצר תוצרים. בדיקת draft פעילה דורשת הרשאה נפרדת. אם השער נכשל, לשמור תוצרי CI ולעצור פרסום.
- [ ] לפני פרסום ציבורי לבדוק זכאות attestation ללא תשלום, להתאים אותה לשני הקבצים ולהשוות digest לתוצר. לתעד unsigned ו־SmartScreen. לסקור lockfiles `Cargo.lock`, `pnpm-lock.yaml` עם כלים זמינים ומורשים, למשל `cargo audit` אם זמין ו־`pnpm audit` עם הרשאת גישה לרשת. תיקונים לפי advisories ישימים. SBOM ייעודי, חתימה בתשלום ו־updater נשארים מחוץ להיקף שאושר.

## C · פיילוט Windows מוגבל (R5)

- [ ] להכין דף קבלה עתידי ב־`docs/ACCEPTANCE.md` לרישום run, SHA, גרסת OS, מצב WebView2/VC++, חשבון רגיל, נתיב עברי ו־snapshot VM. לוודא שה־SHA והקבצים תואמים למניפסט לפני שימוש. קהל ונכסים ספציפיים דורשים אישור הפיילוט.
- [ ] בשני מצבי VM, עם WebView2 ובלעדיו, לבדוק התקנה, הפעלה, שדרוג, הסרה והפעלה מה־ZIP. לבדוק אופליין רק אחרי הכנת התלויות והמודלים, ולתעד התנהגות כאשר bootstrapper צריך רשת או נכס אופציונלי חסר. ממשק האריזה הוא `src-tauri/tauri.windows-package.conf.json`; לבדוק שה־ZIP וה־NSIS מפנים לאותו פרופיל של הפורק ושמזהה Magpie המקורי נפרד. שימוש בפרופילים סינתטיים בלבד.
- [ ] קבלה: אפשר לחפש, לפתוח תצוגה מקדימה ולהפעיל מחדש עם נתיב עברי. התנהגות השדרוג וההסרה מתועדת, דרישת הרשת מובנת וה־unsigned גלוי. לתעד כשל עם שלב, סביבה, run ותוצאה. לחזור ל־VM snapshot ולעצור הרחבת הפיילוט בכשל שמשפיע על החוזה.

## D · מועמד Stage 3

### D1 · הצעת מקור ותקינות פרופיל (S1, S6, S7)

- [ ] לתעד inventory מדויק ומקור מאושר כולל untracked רלוונטיים, עם SHA ותכולת מועמד מבודד. להשוות מול fork main ו־upstream ממוקד. להכניס תיקוני upstream רק אם שויכו לממצא. אין להניח שהראיות הקודמות שייכות לבינארי שייבנה בהמשך.
- [ ] ב־`core/src/db.rs` להפעיל תחילה את בדיקות המיגרציה הקיימות. להוסיף במידת הצורך תרחיש סינתטי ממוקד עבור `migrate_legacy_text_model(&Connection)` ו־`migrate_vector_namespaces(&Connection)`: fresh=Base, legacy בשימוש ללא בחירה=Small, explicit Small נשמר, vectors נשמרים לפי namespace, כשל באמצע rebuild משאיר DB קריא והרצה חוזרת בטוחה. ב־`core/tests/empty_index.rs` לשמור קבלה של פרופיל ריק. להריץ `cargo test --locked -p magpie-core --features dynamic-ort migrate` ולוודא שהפילטר מריץ את המקרים המיועדים.
- [ ] על VM לבצע שדרוג ושחזור של SQLite סינתטי עם WAL. לבדוק פתיחה כפולה, מקום חסר מדומה, hashes/counts לפני שדרוג ואחרי שחזור, ופעולה עם הבינארי הקודם. לתעד דרך לייצר snapshot עקבי תחת תהליך סגור או SQLite backup, ולהבחין בשינויים שאחרי הגיבוי. rollback לפי ה־ADR.
- [ ] ב־`core/src/files.rs`, `src-tauri/src/commands/indexing.rs` וה־profile guard ב־`src-tauri/src/lib.rs` לבדוק החרגה/הסרה, סריקה חוזרת, symlink/junction ושני מזהי פרופיל. להוסיף fixture שמוודא שגם עיבוד שהיה בתור אינו מחזיר טקסט, thumbnails או וקטורים אחרי ההסרה. לתקן רק כשל שהבדיקה מציגה ולבדוק שכל פרופיל נסגר ומשוחזר בנפרד.

### D2 · דגם מעבד ותורים (S2, S3)

- [ ] לבדוק את `selected_text(&Connection)` ו־`selected_image(&Connection)` ב־`core/src/models.rs` ובמסלול `set_text_model` / `set_image_model` ב־`src-tauri/src/commands/models.rs`. על x64 ללא AVX‑512 לבדוק גרף Base נעול, כולל cached/offline ומודל חסר. בכשל, החיפוש המילולי עדיין עובד ואפשר לבחור Small. אין בחירת fallback שקטה. אם צריך גרף חדש, לעצור להחלטה לפי ראיית חומרה ולתת לגרף namespace ייחודי.
- [ ] להוסיף רק בדיקות שחסרות למירוץ החלפה A→B→A, pause/disable במהלך טעינה והורדה, ועצירה/חידוש. להשתמש בנתיב `core/src/download.rs` עם payload סינתטי, כולל Range ו־hash שגויים, וב־`pause_semantic` / `pause_image_semantic`. הבדיקה מוודאת שתוצאה מיושנת לא מתפרסמת וש־OCR/סריקה לא מתחילים שוב בחזרה למרחב שמור. להריץ ממוקד לפי שמות הבדיקות שישולבו, ואז את suite המשותף. בעת כשל לשמר פרופיל ומודל שנבחר ולהשתמש בחיפוש מילולי.
- [ ] לבדוק repository/bookmark/history/clipboard עם Base ו־Large. לאשר שחיפוש מילולי מחזיר תוצאה צפויה ללא טעינת E5 Small נוספת. לאשר SigLIP יחיד ו־toggles נפרדים.

### D3 · חיפוש, OCR, מדיה וביצועים (S3–S5)

- [ ] ליצור fixture סינתטי עבור `core/src/hebrew.rs`, `core/src/search.rs`, `src/App.tsx` עם ניקוד, RTL, עברית־אנגלית, ביטוי, תחילית ו־false positive. לאמת תוכן וסדר מול ציפיות הקורפוס, כולל snippet והדגשה. למדוד top‑1/MRR דו־לשוני בלי לדרוש שיפור שטרם אושר.
- [ ] להרחיב רק לפי פער ב־`core/examples/verify_video_index_input.rs`, `core/examples/verify_local_semantic.rs`, `core/src/videos.rs` או בדיקות OCR המקומיות. לכלול Rivok snippet, PDF טקסט וסרוק עם כשל חלקי, החלפת תמונה ותיקון video poster/shots כאשר FFmpeg או מודל חסר חוזר. להריץ `cargo run --locked -p magpie-core --features dynamic-ort --example verify_video_index_input -- <validation-directory>` ואת דוגמת semantic עם פרמטרים ו־guards שנבדקו מול קוד המועמד. לבדוק חיפוש filename, poster, shots ו־OCR בנפרד.
- [ ] למדוד cold/warm, RSS, latency וזמן אינדוקס על קבוצות סינתטיות מדורגות. תנאי התנהגות מיידי הוא הימנעות מ־OCR וסריקה חוזרת במעבר למרחב שכבר נבנה. להציג נתוני בסיס והצעות לספים לפני פרסום. בכשל חוזרים למועמד האחרון שעבר ומגבילים enrichment מושפע עד תיקון.

### D4 · תצוגה ו־IPC (R7)

- [ ] לבדוק ב־`src-tauri/src/commands/preview.rs`, `src-tauri/src/commands.rs`, `src-tauri/capabilities/default.json`, `src/App.tsx` ו־`src-tauri/tauri.conf.json`: טקסט דמוי HTML מוצג כטקסט, נתיב/ניווט מוגבלים לצורך הממשק ו־preview של text/image/video פועל. למפות פעולות IPC וגבולות main מול תוכן מקומי.
- [ ] לפי הראיות להציע שינוי CSP ממוקד ולבדוק media data URLs, CSS, dialog ו־IPC על desktop. להפריד ממצא הדורש תיקון מהקשחה כללית. אם שינוי policy שובר התנהגות, לחזור ל־policy הקודמת ולהשאיר בדיקות תצוגה. ממצא מאומת בעל השפעה על תנאי הפרסום מחייב סקירה לפני המשך.

## סקירת מועמד ותנאי מסירה עתידיים

- [ ] לפני שינוי התנהגותי, להריץ את ה־fixture על בסיס המועמד ולוודא שהכשל מתאים לסיבה. לתקן מינימלית, להריץ ממוקד, ואז `cargo test --locked --workspace --features dynamic-ort`, `cargo clippy --locked --workspace --features dynamic-ort --all-targets -- -D warnings` ו־`pnpm build`, רק בהרשאה, עם ORT נעול וסביבה סינתטית. אם בדיקה קיימת כבר מכסה את החוזה, לשמור אותה ולהימנע מכפילות.
- [ ] review בכל שער על ידי בעל הביצוע, עם ראיות קלט/פלט, טווח diff וה־SHA. מוקדי review: ref זז, מניפסט כפול, שחזור WAL, השלמה מתור אחרי הסרה, ותוצאה מיושנת אחרי החלפת מודל. לסמן דילוג ותלות ראיה בגלוי.
- [ ] לפני החלטת פרסום: להציג ראיות A–D הרלוונטיות, תוצאת הפיילוט, תוצאת מעבד ללא AVX‑512, תוצאת שחזור והחרגה, סטטוס CSP/IPC וספי ביצועים מוצעים. לקבוע ספים ולאשר פעולות פרסום בנפרד. אין לנחש מדדים, ממצאי audit, זמינות attestation או הצורך בגרף חלופי.
