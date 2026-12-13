package org.nvforever.android;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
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
 * Orchestrates the all-in-one Android PR playtest suite (#5137 + #5101 + #5026),
 * packages screenshots, logs, JSON and Markdown reports into a ZIP, and supports
 * Android Share Sheet export plus optional user-entered HTTP PUT upload.
 */
final class AndroidTestSuite {
    private static final String PREFS = "android_suite";
    private static final String KEY_ACTIVE = "active";
    private static final String KEY_RUN_ID = "run_id";
    private static final String KEY_INDEX = "index";
    private static final String KEY_PASS_STARTED_MS = "pass_started_ms";
    private static final String KEY_LAST_ZIP = "last_zip";
    private static final String KEY_LAST_SUMMARY = "last_summary";
    private static final String KEY_UPLOAD_URL = "upload_url";
    private static final String KEY_UPLOAD_TOKEN = "upload_token";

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

        PassSpec(String id, String title, String pr, String cell, String pos, String heading, String pitch,
                 String hour, String upscaler, String quality, String shadowFilter, int frameCap,
                 boolean vsync, String overlayMode, float warmupSecs, float measureSecs) {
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
        }
    }

    static final PassSpec[] PASSES = new PassSpec[]{
        // PR #5137: Telemetry overlay (CPU, GPU, RAM, VRAM) + startup memory budget log
        new PassSpec(
            "01_5137_telemetry_overlay",
            "#5137 Telemetry Overlay (CPU/GPU/RAM/VRAM)",
            "#5137",
            "Goodsprings", "-68375,4800,8700", "180", "-5", "12",
            "sgsr2", "performance", "gaussian", 60, true, "full", 4.0f, 3.0f
        ),
        // PR #5101: TBDR water + transparency + HUD intact (native + upscaled)
        new PassSpec(
            "02_5101_water_native",
            "#5101 Water Native (100%)",
            "#5101",
            "17,-23", "65664,-90752,-2178", "107", "-15", "12",
            "off", "", "gaussian", 60, true, "minimal", 4.0f, 2.0f
        ),
        new PassSpec(
            "03_5101_water_upscaled",
            "#5101 Water Upscaled (SGSR 2 50%)",
            "#5101",
            "17,-23", "65664,-90752,-2178", "107", "-15", "12",
            "sgsr2", "performance", "gaussian", 60, true, "minimal", 4.0f, 2.0f
        ),
        // PR #5026: Battery A/B (FSR 3.1 50% vs SGSR 2 33% Ultra Perf) - Actual 30 FPS preset + Uncapped
        new PassSpec(
            "04_5026_battery_fsr31_50pct_preset",
            "#5026 Battery Preset — FSR 3.1 (50%, 30 FPS)",
            "#5026",
            "Goodsprings", "-68375,4800,8700", "180", "-5", "12",
            "fsr", "performance", "hardware2x2", 30, true, "full", 4.0f, 8.0f
        ),
        new PassSpec(
            "05_5026_battery_sgsr2_33pct_preset",
            "#5026 Battery Preset — SGSR 2 (33% Ultra Perf, 30 FPS)",
            "#5026",
            "Goodsprings", "-68375,4800,8700", "180", "-5", "12",
            "sgsr2", "ultra-performance", "hardware2x2", 30, true, "full", 4.0f, 8.0f
        ),
        new PassSpec(
            "06_5026_battery_fsr31_50pct_uncapped",
            "#5026 Battery Headroom — FSR 3.1 (50%, Uncapped)",
            "#5026",
            "Goodsprings", "-68375,4800,8700", "180", "-5", "12",
            "fsr", "performance", "hardware2x2", 0, false, "full", 4.0f, 8.0f
        ),
        new PassSpec(
            "07_5026_battery_sgsr2_33pct_uncapped",
            "#5026 Battery Headroom — SGSR 2 (33% Ultra Perf, Uncapped)",
            "#5026",
            "Goodsprings", "-68375,4800,8700", "180", "-5", "12",
            "sgsr2", "ultra-performance", "hardware2x2", 0, false, "full", 4.0f, 8.0f
        ),
        // PR #5026: Balanced A/B (FSR 3.1 67% vs SGSR 2 50%) - Actual 30 FPS preset + Uncapped
        new PassSpec(
            "08_5026_balanced_fsr31_67pct_preset",
            "#5026 Balanced Preset — FSR 3.1 (67%, 30 FPS)",
            "#5026",
            "Goodsprings", "-68375,4800,8700", "180", "-5", "12",
            "fsr", "quality", "gaussian", 30, true, "full", 4.0f, 8.0f
        ),
        new PassSpec(
            "09_5026_balanced_sgsr2_50pct_preset",
            "#5026 Balanced Preset — SGSR 2 (50% Perf, 30 FPS)",
            "#5026",
            "Goodsprings", "-68375,4800,8700", "180", "-5", "12",
            "sgsr2", "performance", "gaussian", 30, true, "full", 4.0f, 8.0f
        ),
        new PassSpec(
            "10_5026_balanced_fsr31_67pct_uncapped",
            "#5026 Balanced Headroom — FSR 3.1 (67%, Uncapped)",
            "#5026",
            "Goodsprings", "-68375,4800,8700", "180", "-5", "12",
            "fsr", "quality", "gaussian", 0, false, "full", 4.0f, 8.0f
        ),
        new PassSpec(
            "11_5026_balanced_sgsr2_50pct_uncapped",
            "#5026 Balanced Headroom — SGSR 2 (50% Perf, Uncapped)",
            "#5026",
            "Goodsprings", "-68375,4800,8700", "180", "-5", "12",
            "sgsr2", "performance", "gaussian", 0, false, "full", 4.0f, 8.0f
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
            return "Ready · 11 automated passes (~2 min)";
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
        prefs(ctx).edit()
            .putBoolean(KEY_ACTIVE, true)
            .putString(KEY_RUN_ID, runId)
            .putInt(KEY_INDEX, 0)
            .putLong(KEY_PASS_STARTED_MS, System.currentTimeMillis())
            .apply();
        return preparePassArgs(ctx, runId, 0);
    }

    static void cancelRun(Context ctx) {
        prefs(ctx).edit().putBoolean(KEY_ACTIVE, false).apply();
    }

    /**
     * Collects the finished pass's log/result and returns either:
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
        copyLatestEngineLog(ctx, dir, spec.id, startedMs);
        File resultFile = new File(new File(dir, "results"), spec.id + ".json");
        if (!resultFile.isFile()) {
            JSONObject fallback = new JSONObject();
            fallback.put("id", spec.id);
            fallback.put("title", spec.title);
            fallback.put("pr", spec.pr);
            fallback.put("status", "error");
            fallback.put("error", (errorFromGame != null && !errorFromGame.isEmpty())
                ? errorFromGame : "Game process exited without writing result JSON");
            writeUtf8(resultFile, fallback.toString(2));
        }

        int next = idx + 1;
        if (next < PASSES.length) {
            p.edit()
                .putInt(KEY_INDEX, next)
                .putLong(KEY_PASS_STARTED_MS, System.currentTimeMillis())
                .apply();
            return preparePassArgs(ctx, runId, next);
        }

        p.edit().putBoolean(KEY_ACTIVE, false).apply();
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
                results.add(new JSONObject(readUtf8(f)));
            } else {
                JSONObject missing = new JSONObject();
                missing.put("id", spec.id);
                missing.put("title", spec.title);
                missing.put("pr", spec.pr);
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
        cfg.put("result_json", resultFile.getAbsolutePath());
        writeUtf8(configFile, cfg.toString(2));

        JSONArray args = new JSONArray();
        args.put("--play");
        args.put("--cell");
        args.put(spec.cell);
        args.put("--pos=" + spec.pos);
        args.put("--heading");
        args.put(spec.heading);
        args.put("--pitch=" + spec.pitch);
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
        args.put("--android-player-start");
        args.put("--android-suite");
        args.put(configFile.getAbsolutePath());
        return args.toString();
    }

    private static void copyLatestEngineLog(Context ctx, File dir, String passId, long minModifiedMs) {
        File logsHome = new File(new File(ctx.getFilesDir(), "home"), "logs");
        File[] files = logsHome.listFiles((d, name) -> name.startsWith("nvforever-") && name.endsWith(".log"));
        if (files == null || files.length == 0) return;
        Arrays.sort(files, Comparator.comparingLong(File::lastModified).reversed());
        File newest = files[0];
        if (newest.lastModified() + 5000L < minModifiedMs) return;
        File dest = new File(new File(dir, "logs"), passId + ".log");
        try {
            copyFile(newest, dest);
        } catch (IOException ignored) {}
    }

    private static JSONObject buildSummaryJson(String appVersion, String runId, List<JSONObject> results) throws JSONException {
        JSONObject root = new JSONObject();
        root.put("suite_version", 1);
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

        JSONArray pairs = new JSONArray();
        addPair(pairs, results, "Battery Preset (30 FPS, Fast shadows)", "04_5026_battery_fsr31_50pct_preset", "05_5026_battery_sgsr2_33pct_preset");
        addPair(pairs, results, "Battery Uncapped (VSync Off, Fast shadows)", "06_5026_battery_fsr31_50pct_uncapped", "07_5026_battery_sgsr2_33pct_uncapped");
        addPair(pairs, results, "Balanced Preset (30 FPS, Smooth shadows)", "08_5026_balanced_fsr31_67pct_preset", "09_5026_balanced_sgsr2_50pct_preset");
        addPair(pairs, results, "Balanced Uncapped (VSync Off, Smooth shadows)", "10_5026_balanced_fsr31_67pct_uncapped", "11_5026_balanced_sgsr2_50pct_uncapped");
        root.put("ab_comparisons", pairs);
        return root;
    }

    private static void addPair(JSONArray pairs, List<JSONObject> results, String label, String fsrId, String sgsrId) throws JSONException {
        JSONObject fsr = findResult(results, fsrId);
        JSONObject sgsr = findResult(results, sgsrId);
        if (fsr == null || sgsr == null) return;
        JSONObject p = new JSONObject();
        p.put("label", label);
        p.put("fsr_id", fsrId);
        p.put("sgsr2_id", sgsrId);
        double fsrFps = fsr.optDouble("median_fps", 0.0);
        double sgsrFps = sgsr.optDouble("median_fps", 0.0);
        double fsrMs = fsr.optDouble("avg_ms", 0.0);
        double sgsrMs = sgsr.optDouble("avg_ms", 0.0);
        p.put("fsr_median_fps", fsrFps);
        p.put("sgsr2_median_fps", sgsrFps);
        p.put("fsr_avg_ms", fsrMs);
        p.put("sgsr2_avg_ms", sgsrMs);
        if (fsrFps > 0.0) p.put("fps_delta_pct", ((sgsrFps - fsrFps) / fsrFps) * 100.0);
        if (fsrMs > 0.0) p.put("frametime_delta_pct", ((sgsrMs - fsrMs) / fsrMs) * 100.0);
        pairs.put(p);
    }

    private static JSONObject findResult(List<JSONObject> results, String id) {
        for (JSONObject r : results) {
            if (id.equals(r.optString("id"))) return r;
        }
        return null;
    }

    private static String buildSummaryMarkdown(JSONObject summary, List<JSONObject> results) {
        StringBuilder sb = new StringBuilder();
        sb.append("# NVForever Android All-3 PR Playtest Report\n\n");
        sb.append("- **Run ID:** `").append(summary.optString("run_id")).append("`\n");
        sb.append("- **App Version:** `").append(summary.optString("app_version")).append("`\n");
        sb.append("- **Device:** ").append(summary.optString("device_manufacturer")).append(" ")
            .append(summary.optString("device_model"))
            .append(" (Android ").append(summary.optString("android_release")).append(" / SDK ")
            .append(summary.optInt("android_sdk")).append(")\n");
        sb.append("- **GPU:** ").append(summary.optString("gpu_name", "unknown"))
            .append(" (").append(summary.optString("gpu_backend", "unknown")).append(" · ")
            .append(summary.optString("gpu_driver_info", "unknown")).append(")\n");
        sb.append("- **Startup Memory Budget:** `").append(summary.optString("memory_budget_line", "not captured")).append("`\n\n");

        sb.append("## PR #5137 — Android Telemetry (RAM, Unified GPU Memory, CPU & GPU)\n\n");
        JSONObject p1 = findResult(results, "01_5137_telemetry_overlay");
        if (p1 != null) {
            sb.append("- Screenshot: `screenshots/01_5137_telemetry_overlay.png` (saved=")
                .append(p1.optBoolean("screenshot_saved")).append(")\n");
            sb.append("- CPU avg: ").append(fmtOpt(p1, "cpu_pct_avg", "%.1f%%"))
                .append(" (").append(fmtOpt(p1, "game_cores_avg", "%.2f cores")).append(")\n");
            sb.append("- GPU avg: ").append(fmtOpt(p1, "gpu_pct_avg", "%.1f%%"))
                .append(" (scope: ").append(p1.optString("gpu_scope", "unknown")).append(")\n");
            sb.append("- RAM process: ").append(p1.isNull("ram_process_mb") ? "n/a" : p1.optLong("ram_process_mb") + " MB")
                .append(", machine share: ").append(fmtOpt(p1, "ram_share_pct", "%.1f%%")).append("\n");
            sb.append("- VRAM used/budget/capacity (MB): ")
                .append(p1.isNull("vram_used_mb") ? "n/a" : p1.optLong("vram_used_mb")).append(" / ")
                .append(p1.isNull("vram_budget_mb") ? "n/a" : p1.optLong("vram_budget_mb")).append(" / ")
                .append(p1.isNull("vram_capacity_mb") ? "n/a" : p1.optLong("vram_capacity_mb")).append("\n\n");
        }

        sb.append("## PR #5101 — TBDR Discard Terminal 3D Depth & MSAA Writebacks\n\n");
        for (String id : new String[]{"02_5101_water_native", "03_5101_water_upscaled"}) {
            JSONObject r = findResult(results, id);
            if (r != null) {
                sb.append("- **").append(r.optString("title")).append(":** ")
                    .append(r.optString("drawn_upscaler")).append(" · ")
                    .append(fmtSize(r.optJSONArray("render_size"))).append(" -> ")
                    .append(fmtSize(r.optJSONArray("output_size")))
                    .append(" · screenshot=`screenshots/").append(id).append(".png` (saved=")
                    .append(r.optBoolean("screenshot_saved")).append(")\n");
            }
        }
        sb.append("\n");

        sb.append("## PR #5026 — SGSR 2 vs FSR 3.1 Real-Phone A/B Benchmark (Goodsprings)\n\n");
        sb.append("| Pass | Upscaler | Render -> Output | Cap / VSync | Median FPS | Avg ms | p95 ms | p99 ms | 1% Low FPS | CPU % | GPU % |\n");
        sb.append("|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|\n");
        for (JSONObject r : results) {
            if (!"#5026".equals(r.optString("pr"))) continue;
            sb.append("| ").append(r.optString("title"))
                .append(" | ").append(r.optString("drawn_upscaler"))
                .append(" | ").append(fmtSize(r.optJSONArray("render_size"))).append(" -> ").append(fmtSize(r.optJSONArray("output_size")))
                .append(" | ").append(r.optInt("frame_cap") == 0 ? "Uncapped" : r.optInt("frame_cap") + " FPS")
                .append(r.optBoolean("vsync") ? " / VSync" : " / NoVSync")
                .append(" | ").append(fmtDouble(r.optDouble("median_fps", 0.0), "%.1f"))
                .append(" | ").append(fmtDouble(r.optDouble("avg_ms", 0.0), "%.2f"))
                .append(" | ").append(fmtDouble(r.optDouble("p95_ms", 0.0), "%.2f"))
                .append(" | ").append(fmtDouble(r.optDouble("p99_ms", 0.0), "%.2f"))
                .append(" | ").append(fmtDouble(r.optDouble("one_percent_low_fps", 0.0), "%.1f"))
                .append(" | ").append(fmtOpt(r, "cpu_pct_avg", "%.0f%%"))
                .append(" | ").append(fmtOpt(r, "gpu_pct_avg", "%.0f%%"))
                .append(" |\n");
        }
        sb.append("\n### A/B Summary Deltas (SGSR 2 vs FSR 3.1)\n\n");
        JSONArray pairs = summary.optJSONArray("ab_comparisons");
        if (pairs != null) {
            for (int i = 0; i < pairs.length(); i++) {
                JSONObject p = pairs.optJSONObject(i);
                if (p == null) continue;
                sb.append("- **").append(p.optString("label")).append(":** FSR ")
                    .append(fmtDouble(p.optDouble("fsr_median_fps", 0.0), "%.1f")).append(" FPS (")
                    .append(fmtDouble(p.optDouble("fsr_avg_ms", 0.0), "%.2f")).append(" ms) vs SGSR 2 ")
                    .append(fmtDouble(p.optDouble("sgsr2_median_fps", 0.0), "%.1f")).append(" FPS (")
                    .append(fmtDouble(p.optDouble("sgsr2_avg_ms", 0.0), "%.2f")).append(" ms)");
                if (!p.isNull("fps_delta_pct")) {
                    sb.append(String.format(Locale.ROOT, " -> **%+.1f%% FPS, %+.1f%% frame time**",
                        p.optDouble("fps_delta_pct"), p.optDouble("frametime_delta_pct")));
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
