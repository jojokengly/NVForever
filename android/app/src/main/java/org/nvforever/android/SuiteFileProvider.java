package org.nvforever.android;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.util.Locale;

/** Read-only ContentProvider exposing packaged suite ZIPs and reports to Android Share Sheet. */
public final class SuiteFileProvider extends ContentProvider {
    static File suiteRootDir(Context context) {
        File external = context.getExternalFilesDir(null);
        File base = external != null ? external : context.getFilesDir();
        return new File(base, "suite");
    }

    static Uri uriFor(Context context, File file) throws IOException {
        File root = suiteRootDir(context).getCanonicalFile();
        File target = file.getCanonicalFile();
        String rootPath = root.getPath();
        String targetPath = target.getPath();
        if (!targetPath.startsWith(rootPath + File.separator) || !target.isFile()) {
            throw new IllegalArgumentException("Suite file must reside under suite directory");
        }
        String rel = targetPath.substring(rootPath.length() + 1);
        Uri.Builder builder = new Uri.Builder()
            .scheme("content")
            .authority(context.getPackageName() + ".suite");
        for (String part : rel.split(java.util.regex.Pattern.quote(File.separator))) {
            if (!part.isEmpty()) builder.appendPath(part);
        }
        return builder.build();
    }

    private File resolveFile(Uri uri) throws FileNotFoundException {
        Context context = getContext();
        if (context == null || uri == null || uri.getPathSegments().isEmpty()) {
            throw new FileNotFoundException("Suite provider unavailable");
        }
        try {
            File root = suiteRootDir(context).getCanonicalFile();
            File current = root;
            for (String segment : uri.getPathSegments()) {
                if (segment == null || segment.isEmpty() || ".".equals(segment) || "..".equals(segment)
                        || segment.contains("/") || segment.contains("\\")) {
                    throw new SecurityException("Invalid suite URI path segment");
                }
                current = new File(current, segment);
            }
            File target = current.getCanonicalFile();
            if (!target.getPath().startsWith(root.getPath() + File.separator) || !target.isFile()) {
                throw new FileNotFoundException("Suite artifact not found");
            }
            return target;
        } catch (IOException e) {
            throw new FileNotFoundException(e.getMessage());
        }
    }

    @Override public boolean onCreate() { return true; }

    @Override public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        if (!"r".equals(mode)) throw new SecurityException("Suite provider is read-only");
        return ParcelFileDescriptor.open(resolveFile(uri), ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override public String getType(Uri uri) {
        String path = uri.getLastPathSegment();
        if (path == null) return "application/octet-stream";
        String lower = path.toLowerCase(Locale.ROOT);
        if (lower.endsWith(".zip")) return "application/zip";
        if (lower.endsWith(".png")) return "image/png";
        if (lower.endsWith(".json")) return "application/json";
        if (lower.endsWith(".md") || lower.endsWith(".log") || lower.endsWith(".txt")) return "text/plain";
        return "application/octet-stream";
    }

    @Override public Cursor query(Uri uri, String[] projection, String selection, String[] selectionArgs, String sortOrder) {
        try {
            File file = resolveFile(uri);
            String[] cols = projection == null ? new String[]{OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE} : projection;
            MatrixCursor cursor = new MatrixCursor(cols, 1);
            Object[] row = new Object[cols.length];
            for (int i = 0; i < cols.length; i++) {
                if (OpenableColumns.DISPLAY_NAME.equals(cols[i])) row[i] = file.getName();
                else if (OpenableColumns.SIZE.equals(cols[i])) row[i] = file.length();
            }
            cursor.addRow(row);
            return cursor;
        } catch (FileNotFoundException e) {
            return new MatrixCursor(new String[0], 0);
        }
    }

    @Override public Uri insert(Uri uri, ContentValues values) { throw new UnsupportedOperationException(); }
    @Override public int delete(Uri uri, String selection, String[] selectionArgs) { throw new UnsupportedOperationException(); }
    @Override public int update(Uri uri, ContentValues values, String selection, String[] selectionArgs) { throw new UnsupportedOperationException(); }
}
