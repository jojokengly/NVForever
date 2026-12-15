package org.nvforever.android;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import java.io.BufferedInputStream;
import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Comparator;
import java.util.Date;
import java.util.List;
import java.util.Locale;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Orchestrates the unified Android v4.2 playtest suite (#7982 + #5101 + #7983 + #7981),
 * running 3 short, targeted SGSR 2 + tbdr_discard=true passes with a clean 3-second
 * cooldown between scenes, packaging screenshots, logs, crash reports, JSON and Markdown
 * reports into a ZIP, and supporting Android Share Sheet export plus optional HTTP PUT upload.
 */
final class AndroidTestSuite {
    private static final String PREFS = "android_suite";
    private static final String KEY_ACTIVE = "active";
    private static final String KEY_RUN_ID = "run_id";
    static final String EXTRA_STARTED_SENTINEL = "suite_started_sentinel";
    private static final String KEY_INDEX = "index";
    private static final String KEY_PASS_STARTED_MS = "pass_started_ms";
    private static final String KEY_AWAITING_LAUNCH = "awaiting_launch";
    private static final String KEY_PENDING_ARGS = "pending_args";
    private static final String KEY_LAST_ZIP = "last_zip";
    private static final String KEY_LAST_SUMMARY = "last_summary";
    private static final String KEY_UPLOAD_URL = "upload_url";
    private static final String KEY_UPLOAD_TOKEN = "upload_token";

    private static final String GOODSPRINGS_CELL = "Goodsprings";
    private static final String GOODSPRINGS_POS = "-68650,2450,8800";
    private static final String GOODSPRINGS_HEADING = "15";
    private static final String GOODSPRINGS_PITCH = "-5";

    private static final String WATER_CELL = "17,-23";
    private static final String WATER_POS = "65664,-90752,-2178";
    private static final String WATER_HEADING = "107";
    private static final String WATER_PITCH = "-22";

    static final class PassSpec {
        final String id;
        final String title;
        final String pr;
        final String cell;
        final String pos;
        final String heading;
        final String pitch;
        final String hour;
        final String upscaler;
        final String quality;
        final String shadowFilter;
        final int frameCap;
        final boolean vsync;
        final String overlayMode;
        final float warmupSecs;
        final float measureSecs;
        final boolean tbdrDiscard;

        PassSpec(String id, String title, String pr, String cell, String pos, String heading, String pitch,
                 String hour, String upscaler, String quality, String shadowFilter, int frameCap,
                 boolean vsync, String overlayMode, float warmupSecs, float measureSecs, boolean tbdrDiscard) {
            this.id = id;
            this.title = title;
            this.pr = pr;
            this.cell = cell;
            this.pos = pos;
            this.heading = heading;
            this.pitch = pitch;
            this.hour = hour;
            this.upscaler = upscaler;
            this.quality = quality;
            this.shadowFilter = shadowFilter;
            this.frameCap = frameCap;
            this.vsync = vsync;
            this.overlayMode = overlayMode;
            this.warmupSecs = warmupSecs;
            this.measureSecs = measureSecs;
            this.tbdrDiscard = tbdrDiscard;
        }
    }

    private static final String TOUCH_HUD_CELL = "GSDocMitchellHouse";

    static final PassSpec[] PASSES = new PassSpec[]{
        // Pass 1: GSDocMitchellHouse — SGSR 2 + tbdr_discard=true (verifies #7982 HUD + #5101 depth discard indoors)
        new PassSpec(
            "01_7982_5101_doc_mitchell_house",
            "#7982 + #5101 Doc Mitchell House (SGSR 2 + TBDR Discard)",
            "#7982/#5101",
            TOUCH_HUD_CELL, "", "", "", "12",
            "sgsr2", "performance", "gaussian", 60, true, "full", 2.0f, 1.5f, true
        ),
        // Pass 2: Cottonwood Cove Water — SGSR 2 + tbdr_discard=true (verifies #7983 water + #7981 + #5101)
        new PassSpec(
            "02_7983_cottonwood_cove_water",
            "#7983 Cottonwood Cove Water (SGSR 2 + TBDR Discard + Early-Z)",
            "#7983",
            WATER_CELL, WATER_POS, WATER_HEADING, WATER_PITCH, "12",
            "sgsr2", "performance", "gaussian", 60, true, "full", 3.0f, 2.0f, true
        ),
        // Pass 3: Goodsprings Exterior — SGSR 2 + tbdr_discard=true (verifies #7981 exterior streaming + #5101)
        new PassSpec(
            "03_7981_goodsprings_exterior",
            "#7981 Goodsprings Exterior (SGSR 2 + TBDR Discard + Slab Cap)",
            "#7981",
            GOODSPRINGS_CELL, GOODSPRINGS_POS, GOODSPRINGS_HEADING, GOODSPRINGS_PITCH, "12",
            "sgsr2", "performance", "gaussian", 60, true, "full", 3.0f, 2.0f, true
        )
    };

    private AndroidTestSuite() {}

    private static SharedPreferences prefs(Context ctx) {
        return ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
    }

    static boolean isRunning(Context ctx) {
        return prefs(ctx).getBoolean(KEY_ACTIVE, false);
    }

    static int currentIndex(Context ctx) {
        return prefs(ctx).getInt(KEY_INDEX, 0);
    }

    static String currentStatusLabel(Context ctx) {
        if (!isRunning(ctx)) {
            File zip = lastZip(ctx);
            if (zip != null) return "Latest bundle ready: " + zip.getName();
            return "Ready · 3 phone-safe passes (~30-45s, 3s cooldown)";
        }
        int idx = Math.max(0, Math.min(currentIndex(ctx), PASSES.length - 1));
        return String.format(Locale.ROOT, "Running pass %d/%d: %s", idx + 1, PASSES.length, PASSES[idx].title);
    }

    static File lastZip(Context ctx) {
        String path = prefs(ctx).getString(KEY_LAST_ZIP, "");
        if (path == null || path.isEmpty()) return null;
        File f = new File(path);
        return f.isFile() ? f : null;
    }

    static String lastSummary(Context ctx) {
        return prefs(ctx).getString(KEY_LAST_SUMMARY, "");
    }

    static String uploadUrl(Context ctx) {
        return prefs(ctx).getString(KEY_UPLOAD_URL, "");
    }

    static String uploadToken(Context ctx) {
        return prefs(ctx).getString(KEY_UPLOAD_TOKEN, "");
    }

    static void saveUploadConfig(Context ctx, String url, String token) {
        prefs(ctx).edit()
            .putString(KEY_UPLOAD_URL, url == null ? "" : url.trim())
            .putString(KEY_UPLOAD_TOKEN, token == null ? "" : token.trim())
            .apply();
    }

    static String beginNewRun(Context ctx) throws IOException, JSONException {
        String stamp = new SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).format(new Date());
        String runId = "run-" + stamp;
        File dir = runDir(ctx, runId);
        ensureDirs(dir);
        String args = preparePassArgs(ctx, runId, 0);
        prefs(ctx).edit()
            .putBoolean(KEY_ACTIVE, true)
            .putString(KEY_RUN_ID, runId)
            .putInt(KEY_INDEX, 0)
            .putLong(KEY_PASS_STARTED_MS, System.currentTimeMillis())
            .putBoolean(KEY_AWAITING_LAUNCH, true)
            .putString(KEY_PENDING_ARGS, args)
            .commit();
        return args;
    }

    private static File startedSentinelFile(Context ctx, String runId, int idx) {
        return new File(runDir(ctx, runId), "pass_" + idx + ".started");
    }

    static String currentStartedSentinelPath(Context ctx) {
        SharedPreferences p = prefs(ctx);
        if (!p.getBoolean(KEY_ACTIVE, false)) return "";
        String runId = p.getString(KEY_RUN_ID, "");
        int idx = p.getInt(KEY_INDEX, -1);
        if (runId.isEmpty() || idx < 0 || idx >= PASSES.length) return "";
        return startedSentinelFile(ctx, runId, idx).getAbsolutePath();
    }

    static boolean hasCurrentPassStarted(Context ctx) {
        String path = currentStartedSentinelPath(ctx);
        return !path.isEmpty() && new File(path).isFile();
    }

    /** Called in the `:game` process from `GameActivity.onCreate()` to confirm the pass actually started. */
    static void writeStartedSentinel(String sentinelPath) {
        if (sentinelPath == null || sentinelPath.isEmpty()) return;
        File f = new File(sentinelPath);
        File parent = f.getParentFile();
        if (parent != null && !parent.isDirectory()) {
            parent.mkdirs();
        }
        try {
            writeUtf8(f, String.valueOf(System.currentTimeMillis()));
        } catch (IOException ignored) {}
    }

    static boolean isAwaitingLaunch(Context ctx) {
        return prefs(ctx).getBoolean(KEY_AWAITING_LAUNCH, false);
    }

    static String pendingArgs(Context ctx) {
        return prefs(ctx).getString(KEY_PENDING_ARGS, "");
    }

    static void markPassLaunched(Context ctx) {
        long startedMs = System.currentTimeMillis();
        String sentinel = currentStartedSentinelPath(ctx);
        if (!sentinel.isEmpty()) {
            File f = new File(sentinel);
            if (f.isFile() && f.lastModified() > 0L) {
                startedMs = f.lastModified();
            }
        }
        prefs(ctx).edit()
            .putBoolean(KEY_AWAITING_LAUNCH, false)
            .putString(KEY_PENDING_ARGS, "")
            .putLong(KEY_PASS_STARTED_MS, startedMs)
            .apply();
    }

    static void cancelRun(Context ctx) {
        prefs(ctx).edit()
            .putBoolean(KEY_ACTIVE, false)
            .putBoolean(KEY_AWAITING_LAUNCH, false)
            .putString(KEY_PENDING_ARGS, "")
            .apply();
    }

    private static final class PassLogs {
        final List<String> crashFiles = new ArrayList<>();
        String firstError = "";
    }

    /**
     * Collects the finished pass's log/crash reports/result and returns either:
     * - JSON args string to launch the next pass, or
     * - null if all passes are complete (after finalizing the summary & ZIP).
     */
    static String onPassFinished(Context ctx, String errorFromGame) throws IOException, JSONException {
        SharedPreferences p = prefs(ctx);
        if (!p.getBoolean(KEY_ACTIVE, false)) return null;
        String runId = p.getString(KEY_RUN_ID, "");
        int idx = p.getInt(KEY_INDEX, 0);
        long startedMs = p.getLong(KEY_PASS_STARTED_MS, 0L);
        if (runId.isEmpty() || idx < 0 || idx >= PASSES.length) {
            p.edit().putBoolean(KEY_ACTIVE, false).apply();
            return null;
        }
        File dir = runDir(ctx, runId);
        PassSpec spec = PASSES[idx];
        PassLogs logs = copyPassLogsAndCrashes(ctx, dir, spec.id, startedMs);
        File resultFile = new File(new File(dir, "results"), spec.id + ".json");
        if (!resultFile.isFile()) {
            JSONObject fallback = new JSONObject();
            fallback.put("id", spec.id);
            fallback.put("title", spec.title);
            fallback.put("pr", spec.pr);
            fallback.put("tbdr_discard", spec.tbdrDiscard);
            fallback.put("status", "error");
            String msg = (errorFromGame != null && !errorFromGame.isEmpty())
                ? errorFromGame : "Game process exited without writing result JSON";
            fallback.put("error", msg);
            if (!logs.firstError.isEmpty()) {
                fallback.put("first_error", logs.firstError);
            }
            if (!logs.crashFiles.isEmpty()) {
                fallback.put("crash_files", new JSONArray(logs.crashFiles));
            }
            writeUtf8(resultFile, fallback.toString(2));
        } else if (!logs.crashFiles.isEmpty() || !logs.firstError.isEmpty()) {
            try {
                JSONObject existing = new JSONObject(readUtf8(resultFile));
                if (!logs.firstError.isEmpty()) existing.put("first_error", logs.firstError);
                if (!logs.crashFiles.isEmpty()) existing.put("crash_files", new JSONArray(logs.crashFiles));
                writeUtf8(resultFile, existing.toString(2));
            } catch (Exception ignored) {}
        }

        int next = idx + 1;
        if (next < PASSES.length) {
            String nextArgs = preparePassArgs(ctx, runId, next);
            p.edit()
                .putInt(KEY_INDEX, next)
                .putLong(KEY_PASS_STARTED_MS, System.currentTimeMillis())
                .putBoolean(KEY_AWAITING_LAUNCH, true)
                .putString(KEY_PENDING_ARGS, nextArgs)
                .commit();
            return nextArgs;
        }

        p.edit()
            .putBoolean(KEY_ACTIVE, false)
            .putBoolean(KEY_AWAITING_LAUNCH, false)
            .putString(KEY_PENDING_ARGS, "")
            .apply();
        finalizeRun(ctx, runId);
        return null;
    }

    static File finalizeRun(Context ctx, String runId) throws IOException, JSONException {
        File dir = runDir(ctx, runId);
        ensureDirs(dir);
        List<JSONObject> results = new ArrayList<>();
        for (PassSpec spec : PASSES) {
            File f = new File(new File(dir, "results"), spec.id + ".json");
            if (f.isFile()) {
                JSONObject r = new JSONObject(readUtf8(f));
                if (!r.has("tbdr_discard")) r.put("tbdr_discard", spec.tbdrDiscard);
                results.add(r);
            } else {
                JSONObject missing = new JSONObject();
                missing.put("id", spec.id);
                missing.put("title", spec.title);
                missing.put("pr", spec.pr);
                missing.put("tbdr_discard", spec.tbdrDiscard);
                missing.put("status", "missing");
                results.add(missing);
            }
        }

        String appVersion = "unknown";
        try {
            String v = ctx.getPackageManager().getPackageInfo(ctx.getPackageName(), 0).versionName;
            if (v != null && !v.isEmpty()) appVersion = v;
        } catch (Exception ignored) {}

        JSONObject summary = buildSummaryJson(appVersion, runId, results);
        File summaryJson = new File(dir, "android_suite_summary.json");
        writeUtf8(summaryJson, summary.toString(2));

        String md = buildSummaryMarkdown(summary, results);
        File summaryMd = new File(dir, "android_suite_summary.md");
        writeUtf8(summaryMd, md);

        File zipFile = new File(SuiteFileProvider.suiteRootDir(ctx), "nvf-android-suite-" + runId + ".zip");
        zipDirectory(dir, zipFile);

        prefs(ctx).edit()
            .putString(KEY_LAST_ZIP, zipFile.getAbsolutePath())
            .putString(KEY_LAST_SUMMARY, md)
            .apply();
        return zipFile;
    }

    private static String preparePassArgs(Context ctx, String runId, int index) throws IOException, JSONException {
        PassSpec spec = PASSES[index];
        File dir = runDir(ctx, runId);
        ensureDirs(dir);

        File shotFile = new File(new File(dir, "screenshots"), spec.id + ".png");
        File resultFile = new File(new File(dir, "results"), spec.id + ".json");
        File configFile = new File(dir, "pass_" + spec.id + "_config.json");

        JSONObject cfg = new JSONObject();
        cfg.put("id", spec.id);
        cfg.put("title", spec.title);
        cfg.put("pr", spec.pr);
        cfg.put("warmup_secs", spec.warmupSecs);
        cfg.put("measure_secs", spec.measureSecs);
        cfg.put("screenshot", shotFile.getAbsolutePath());
        cfg.put("shadow_filter", spec.shadowFilter);
        cfg.put("frame_cap", spec.frameCap);
        cfg.put("vsync", spec.vsync);
        cfg.put("overlay_mode", spec.overlayMode);
        cfg.put("tbdr_discard", spec.tbdrDiscard);
        cfg.put("result_json", resultFile.getAbsolutePath());
        writeUtf8(configFile, cfg.toString(2));

        JSONArray args = new JSONArray();
        args.put("--play");
        args.put("--cell");
        args.put(spec.cell);
        if (!spec.pos.isEmpty()) {
            args.put("--pos=" + spec.pos);
        }
        if (!spec.heading.isEmpty()) {
            args.put("--heading");
            args.put(spec.heading);
        }
        if (!spec.pitch.isEmpty()) {
            args.put("--pitch=" + spec.pitch);
        }
        args.put("--hour");
        args.put(spec.hour);
        args.put("--weather");
        args.put("NVWastelandClear");
        args.put("--day");
        args.put("1");
        args.put("--no-voice");
        args.put("--no-messages");
        args.put("--no-lodgen");
        args.put("--fps");
        args.put("--upscaler");
        args.put(spec.upscaler);
        if (!spec.quality.isEmpty()) {
            args.put("--upscaler-quality");
            args.put(spec.quality);
        }
        args.put("--tbdr-discard=" + (spec.tbdrDiscard ? "on" : "off"));
        args.put("--android-player-start");
        args.put("--android-suite");
        args.put(configFile.getAbsolutePath());
        return args.toString();
    }

    private static PassLogs copyPassLogsAndCrashes(Context ctx, File dir, String passId, long minModifiedMs) {
        PassLogs out = new PassLogs();
        File logsHome = new File(new File(ctx.getFilesDir(), "home"), "logs");
        File logsDestDir = new File(dir, "logs");

        File[] logFiles = logsHome.listFiles((d, name) -> name.startsWith("nvforever-") && name.endsWith(".log"));
        if (logFiles != null && logFiles.length > 0) {
            Arrays.sort(logFiles, Comparator.comparingLong(File::lastModified).reversed());
            File newest = logFiles[0];
            if (newest.lastModified() >= minModifiedMs - 1000L) {
                File dest = new File(logsDestDir, passId + ".log");
                try {
                    copyFile(newest, dest);
                    out.firstError = extractFirstErrorFromLog(dest);
                } catch (IOException ignored) {}
            }
        }

        File[] crashFiles = logsHome.listFiles((d, name) -> name.startsWith("crash-") && name.endsWith(".txt"));
        if (crashFiles != null && crashFiles.length > 0) {
            Arrays.sort(crashFiles, Comparator.comparingLong(File::lastModified).reversed());
            for (File crash : crashFiles) {
                if (crash.lastModified() < minModifiedMs - 1000L) continue;
                String relName = "logs/" + passId + "_" + crash.getName();
                File dest = new File(logsDestDir, passId + "_" + crash.getName());
                try {
                    copyFile(crash, dest);
                    out.crashFiles.add(relName);
                    if (out.firstError.isEmpty()) {
                        out.firstError = extractCrashSummary(dest);
                    }
                } catch (IOException ignored) {}
            }
        }
        return out;
    }

    private static String extractFirstErrorFromLog(File logFile) {
        try (BufferedReader br = new BufferedReader(new InputStreamReader(new FileInputStream(logFile), StandardCharsets.UTF_8))) {
            String line;
            while ((line = br.readLine()) != null) {
                if (line.contains(" ERROR ") || line.contains("Caught DeviceLost") || line.contains("panicked at")) {
                    return line.trim();
                }
            }
        } catch (IOException ignored) {}
        return "";
    }

    private static String extractCrashSummary(File crashFile) {
        try (BufferedReader br = new BufferedReader(new InputStreamReader(new FileInputStream(crashFile), StandardCharsets.UTF_8))) {
            StringBuilder sb = new StringBuilder();
            String line;
            int lines = 0;
            while ((line = br.readLine()) != null && lines < 6) {
                String t = line.trim();
                if (t.isEmpty()) continue;
                if (sb.length() > 0) sb.append(" | ");
                sb.append(t);
                lines++;
            }
            return sb.toString();
        } catch (IOException ignored) {}
        return "";
    }

    private static JSONObject buildSummaryJson(String appVersion, String runId, List<JSONObject> results) throws JSONException {
        JSONObject root = new JSONObject();
        root.put("suite_version", 4);
        root.put("run_id", runId);
        root.put("app_version", appVersion);
        root.put("device_manufacturer", Build.MANUFACTURER);
        root.put("device_model", Build.MODEL);
        root.put("android_release", Build.VERSION.RELEASE);
        root.put("android_sdk", Build.VERSION.SDK_INT);

        String gpuName = null, gpuDriver = null, gpuBackend = null, memBudget = null;
        for (JSONObject r : results) {
            if (gpuName == null && !r.isNull("adapter_name")) gpuName = r.optString("adapter_name", null);
            if (gpuDriver == null && !r.isNull("adapter_driver_info")) gpuDriver = r.optString("adapter_driver_info", null);
            if (gpuBackend == null && !r.isNull("adapter_backend")) gpuBackend = r.optString("adapter_backend", null);
            if (memBudget == null && !r.isNull("memory_budget_line")) memBudget = r.optString("memory_budget_line", null);
        }
        root.put("gpu_name", gpuName == null ? JSONObject.NULL : gpuName);
        root.put("gpu_driver_info", gpuDriver == null ? JSONObject.NULL : gpuDriver);
        root.put("gpu_backend", gpuBackend == null ? JSONObject.NULL : gpuBackend);
        root.put("memory_budget_line", memBudget == null ? JSONObject.NULL : memBudget);

        JSONArray arr = new JSONArray();
        for (JSONObject r : results) arr.put(r);
        root.put("passes", arr);
        return root;
    }

    private static boolean isPassOk(JSONObject r) {
        return r != null && "ok".equals(r.optString("status")) && r.optInt("frames", 0) > 0 && r.optDouble("median_fps", 0.0) > 0.0;
    }

    private static JSONObject findResult(List<JSONObject> results, String id) {
        for (JSONObject r : results) {
            if (id.equals(r.optString("id"))) return r;
        }
        return null;
    }

    private static String tbdrLabel(JSONObject r) {
        return r != null && r.optBoolean("tbdr_discard", true) ? "on" : "off";
    }

    private static String buildSummaryMarkdown(JSONObject summary, List<JSONObject> results) {
        StringBuilder sb = new StringBuilder();
        sb.append("# NVForever Android v4 Lean Phone-Safe Playtest Report (#7981 + #7982 + #7983)\n\n");
        sb.append("- **Run ID:** `").append(summary.optString("run_id")).append("`\n");
        sb.append("- **App Version:** `").append(summary.optString("app_version")).append("`\n");
        sb.append("- **Device:** ").append(summary.optString("device_manufacturer")).append(" ")
            .append(summary.optString("device_model"))
            .append(" (Android ").append(summary.optString("android_release")).append(" / SDK ")
            .append(summary.optInt("android_sdk")).append(")\n");
        sb.append("- **GPU:** ").append(summary.optString("gpu_name", "unknown"))
            .append(" (").append(summary.optString("gpu_backend", "unknown")).append(" · ")
            .append(summary.optString("gpu_driver_info", "unknown").replace('\n', ' ').trim()).append(")\n");
        sb.append("- **Startup Memory Budget:** `").append(summary.optString("memory_budget_line", "not captured")).append("`\n\n");

        sb.append("## Scene Summary (3 Phone-Safe Passes, 3s Cooldown)\n\n");
        sb.append("| Pass | PR | TBDR | Status | Render -> Output | Median FPS | Avg ms | Screenshot |\n");
        sb.append("|---|---|---|---|---|---:|---:|---|\n");
        for (JSONObject r : results) {
            boolean ok = isPassOk(r);
            sb.append("| ").append(r.optString("title"))
                .append(" | ").append(r.optString("pr"))
                .append(" | `").append(tbdrLabel(r)).append("`")
                .append(" | `").append(r.optString("status", "unknown")).append("`")
                .append(" | ").append(ok ? (fmtSize(r.optJSONArray("render_size")) + " -> " + fmtSize(r.optJSONArray("output_size"))) : "? -> ?")
                .append(" | ").append(ok ? fmtDouble(r.optDouble("median_fps", 0.0), "%.1f") : "FAILED")
                .append(" | ").append(ok ? fmtDouble(r.optDouble("avg_ms", 0.0), "%.2f") : "n/a")
                .append(" | `screenshots/").append(r.optString("id")).append(".png` (saved=").append(r.optBoolean("screenshot_saved")).append(")")
                .append(" |\n");
        }
        sb.append("\n");

        JSONObject p1 = findResult(results, "01_7981_goodsprings_tdr_slice");
        if (p1 != null) {
            sb.append("## Scene 1 (#7981) — Goodsprings Single Load & TDR Slice Telemetry\n\n");
            sb.append("- Status: `").append(p1.optString("status", "unknown")).append("`\n");
            sb.append("- TDR Slice: `").append(p1.optString("tdr_slice_diag", "not captured")).append("`\n\n");
        }

        JSONObject p2 = findResult(results, "02_7982_touch_overlay_hud");
        if (p2 != null) {
            sb.append("## Scene 2 (#7982) — Touch Overlay & Perf HUD Clearance\n\n");
            sb.append("- Status: `").append(p2.optString("status", "unknown")).append("`\n");
            sb.append("- Overlay Obstacles: `").append(p2.optString("overlay_diag", "not captured")).append("`\n\n");
        }

        JSONObject p3 = findResult(results, "03_7983_cottonwood_cove_water");
        if (p3 != null) {
            sb.append("## Scene 3 (#7983) — Cottonwood Cove Water Probes A/B/C\n\n");
            sb.append("- Status: `").append(p3.optString("status", "unknown")).append("`\n");
            sb.append("- Water Probes: `").append(p3.optString("water_diag", "not captured")).append("`\n\n");
        }

        boolean anyError = false;
        for (JSONObject r : results) {
            if (!"ok".equals(r.optString("status")) || !r.optString("first_error", "").isEmpty() || r.has("crash_files")) {
                if (!anyError) {
                    sb.append("\n## Errors & Crash Reports\n\n");
                    anyError = true;
                }
                sb.append("- **").append(r.optString("id")).append("** (`").append(r.optString("status")).append("`, tbdr=`")
                    .append(tbdrLabel(r)).append("`): ");
                String err = r.optString("error", "");
                String firstErr = r.optString("first_error", "");
                if (!err.isEmpty()) sb.append(err);
                if (!firstErr.isEmpty()) sb.append(err.isEmpty() ? "" : " · ").append("`").append(firstErr).append("`");
                JSONArray crashes = r.optJSONArray("crash_files");
                if (crashes != null && crashes.length() > 0) {
                    sb.append(" · crash=`").append(crashes.optString(0)).append("`");
                }
                sb.append("\n");
            }
        }
        return sb.toString();
    }

    static String uploadZip(File zipFile, String targetUrl, String optionalToken) throws IOException {
        if (zipFile == null || !zipFile.isFile()) throw new IOException("Suite ZIP file is missing");
        String trimmed = targetUrl == null ? "" : targetUrl.trim();
        if (trimmed.isEmpty()) throw new IOException("Upload URL is empty");
        URL url = new URL(trimmed);
        String scheme = url.getProtocol();
        if (!"http".equalsIgnoreCase(scheme) && !"https".equalsIgnoreCase(scheme)) {
            throw new IOException("Upload URL must start with http:// or https://");
        }
        HttpURLConnection conn = (HttpURLConnection) url.openConnection();
        try {
            conn.setRequestMethod("PUT");
            conn.setDoOutput(true);
            conn.setConnectTimeout(15000);
            conn.setReadTimeout(60000);
            conn.setFixedLengthStreamingMode(zipFile.length());
            conn.setRequestProperty("Content-Type", "application/zip");
            conn.setRequestProperty("X-NVF-Filename", zipFile.getName());
            if (optionalToken != null && !optionalToken.trim().isEmpty()) {
                conn.setRequestProperty("X-NVF-Token", optionalToken.trim());
            }
            byte[] buf = new byte[32768];
            try (InputStream in = new BufferedInputStream(new FileInputStream(zipFile));
                 OutputStream out = conn.getOutputStream()) {
                int n;
                while ((n = in.read(buf)) != -1) out.write(buf, 0, n);
                out.flush();
            }
            int code = conn.getResponseCode();
            InputStream respStream = code >= 400 ? conn.getErrorStream() : conn.getInputStream();
            String body = "";
            if (respStream != null) {
                try (InputStream in = respStream) {
                    ByteArrayOutputStream baos = new ByteArrayOutputStream();
                    byte[] rbuf = new byte[1024];
                    int n;
                    while ((n = in.read(rbuf)) != -1 && baos.size() < 512) baos.write(rbuf, 0, n);
                    body = baos.toString(StandardCharsets.UTF_8.name()).trim();
                }
            }
            if (code < 200 || code >= 300) {
                throw new IOException("HTTP " + code + (body.isEmpty() ? "" : (": " + body)));
            }
            return "HTTP " + code + (body.isEmpty() ? " (uploaded)" : (": " + body));
        } finally {
            conn.disconnect();
        }
    }

    private static String fmtOpt(JSONObject o, String key, String fmt) {
        if (o == null || o.isNull(key)) return "n/a";
        return String.format(Locale.ROOT, fmt, o.optDouble(key, 0.0));
    }

    private static String fmtDouble(double val, String fmt) {
        return String.format(Locale.ROOT, fmt, val);
    }

    private static String fmtSize(JSONArray arr) {
        if (arr == null || arr.length() < 2) return "?";
        return arr.optInt(0) + "x" + arr.optInt(1);
    }

    private static File runDir(Context ctx, String runId) {
        return new File(SuiteFileProvider.suiteRootDir(ctx), runId);
    }

    private static void ensureDirs(File runDir) throws IOException {
        for (File d : new File[]{runDir, new File(runDir, "screenshots"), new File(runDir, "results"), new File(runDir, "logs")}) {
            if (!d.isDirectory() && !d.mkdirs()) {
                throw new IOException("Cannot create suite directory: " + d.getAbsolutePath());
            }
        }
    }

    private static void zipDirectory(File sourceDir, File zipFile) throws IOException {
        File parent = zipFile.getParentFile();
        if (parent != null && !parent.isDirectory() && !parent.mkdirs()) {
            throw new IOException("Cannot create ZIP parent directory");
        }
        File tmp = new File(zipFile.getAbsolutePath() + ".part");
        try (ZipOutputStream zos = new ZipOutputStream(new FileOutputStream(tmp))) {
            zipWalk(sourceDir, sourceDir, zos);
        }
        if (zipFile.exists() && !zipFile.delete()) {
            throw new IOException("Cannot replace old suite ZIP");
        }
        if (!tmp.renameTo(zipFile)) {
            throw new IOException("Cannot finalize suite ZIP");
        }
    }

    private static void zipWalk(File root, File current, ZipOutputStream zos) throws IOException {
        File[] children = current.listFiles();
        if (children == null) return;
        Arrays.sort(children, Comparator.comparing(File::getName));
        byte[] buf = new byte[32768];
        for (File f : children) {
            if (f.isDirectory()) {
                zipWalk(root, f, zos);
            } else {
                String rel = root.toURI().relativize(f.toURI()).getPath();
                zos.putNextEntry(new ZipEntry(rel));
                try (FileInputStream in = new FileInputStream(f)) {
                    int n;
                    while ((n = in.read(buf)) != -1) zos.write(buf, 0, n);
                }
                zos.closeEntry();
            }
        }
    }

    private static void copyFile(File src, File dst) throws IOException {
        byte[] buf = new byte[32768];
        try (FileInputStream in = new FileInputStream(src); FileOutputStream out = new FileOutputStream(dst)) {
            int n;
            while ((n = in.read(buf)) != -1) out.write(buf, 0, n);
        }
    }

    private static String readUtf8(File file) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buf = new byte[8192];
        try (FileInputStream in = new FileInputStream(file)) {
            int n;
            while ((n = in.read(buf)) != -1) out.write(buf, 0, n);
        }
        return out.toString(StandardCharsets.UTF_8.name());
    }

    private static void writeUtf8(File file, String content) throws IOException {
        try (FileOutputStream out = new FileOutputStream(file)) {
            out.write(content.getBytes(StandardCharsets.UTF_8));
        }
    }
}
