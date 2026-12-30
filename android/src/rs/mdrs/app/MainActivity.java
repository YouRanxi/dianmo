package rs.mdrs.app;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.provider.DocumentsContract;

import java.io.ByteArrayOutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.DialogInterface;
import android.content.res.Configuration;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.graphics.pdf.PdfDocument;
import android.os.Bundle;
import android.text.Editable;
import android.text.SpannableStringBuilder;
import android.text.Spanned;
import android.text.TextWatcher;
import android.text.style.BackgroundColorSpan;
import android.text.style.ForegroundColorSpan;
import android.text.style.RelativeSizeSpan;
import android.text.style.StrikethroughSpan;
import android.text.style.StyleSpan;
import android.text.style.TypefaceSpan;
import android.text.style.UnderlineSpan;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.WindowManager;
import android.view.inputmethod.InputMethodManager;
import android.webkit.WebChromeClient;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.CompoundButton;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TableLayout;
import android.widget.TableRow;
import android.widget.TextView;
import android.widget.Toast;
import android.webkit.JavascriptInterface;
import android.webkit.ValueCallback;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;

public class MainActivity extends Activity {
    /// The APK ships arm64-v8a, armeabi-v7a, x86_64 and x86. On anything else,
    //  loadLibrary throws during class initialisation and every native call
    //  becomes ExceptionInInitializerError — a white screen with no explanation.
    //  Record the failure instead and show it.
    private static boolean libLoaded = false;
    static {
        try {
            System.loadLibrary("mdrs");
            libLoaded = true;
        } catch (Throwable t) {
            android.util.Log.e("mdrs", "native library unavailable: " + t);
        }
    }

    public static native String nativeParse(String markdown, int activeLine);
    public static native String nativeDefaultDoc();
    public static native String nativeApi(String method, String path, String body);
    public static native String nativeOpen(String path);
    public static native String nativeOpenText(String text);
    /// Same, but also tells the engine which document this is (a SAF URI), so
    /// drafts and version history do not collapse into one "untitled" slot.
    public static native String nativeOpenTextAt(String text, String path);

    // Theme palette
    private boolean darkMode = true;
    private int bgPrimary;
    private int bgSecondary;
    private int bgCode;
    private int fgPrimary;
    private int fgMuted;
    private int borderCol;
    private int accentCol;
    private int markBgCol;

    // Document state
    private String currentText = "";
    private String currentFileName = "欢迎笔记.md";
    private final ArrayList<String> undoStack = new ArrayList<>();
    private final ArrayList<String> redoStack = new ArrayList<>();
    private boolean sourceMode = false;
    private int editingBlockIndex = -1;
    private JSONObject lastViewJson = null;

    // Native views
    private LinearLayout rootLayout;
    private LinearLayout topBar;
    private TextView titleLabel;
    private ScrollView docScroller;
    private LinearLayout blockContainer;
    private EditText rawSourceEditor;
    private HorizontalScrollView formatScroll;
    private LinearLayout statusBar;
    private TextView statsLabel;
    private TextView modeBtn;
    private TextView themeBtn;
    private volatile WebView webView;
    private volatile WebView activeExportWebView;
    private FrameLayout webHost;
    private final Object docWriteLock = new Object();
    private volatile Uri currentDocUri;
    private volatile String currentDocName = "";
    public static final String ACTION_INSTALL_UPDATE = "rs.mdrs.app.action.INSTALL_UPDATE";
    public static final String EXTRA_APK_NAME = "apkName";
    private static final int REQ_OPEN = 41;
    private static final int REQ_SAVE = 42;
    private static final int REQ_TREE = 43;
    private static final int REQ_INSTALL_PERMISSION = 44;
    private static final int REQ_EXPORT = 45;
    private static final int REQ_EXPORT_PDF = 46;
    private static final int REQ_NOTIF_PERM = 47;
    private static final int REQ_EXPORT_BINARY = 48;
    private String pendingExportText;
    private File pendingExportPdfFile;
    private File pendingExportBinaryFile;
    private String pendingExportBinaryLabel = "文件";
    private java.io.File pendingInstallFile;
    private volatile boolean activityResumed = false;
    private boolean webReady = false;
    private Uri pendingOpenUri;
    private String pendingOpenText;
    private volatile Uri treeUri;
    private final java.util.concurrent.ConcurrentHashMap<String, Uri> assetUriCache = new java.util.concurrent.ConcurrentHashMap<>();
    private final java.util.concurrent.ExecutorService searchExecutor = java.util.concurrent.Executors.newSingleThreadExecutor();
    private final java.util.concurrent.atomic.AtomicInteger latestSearchReqId = new java.util.concurrent.atomic.AtomicInteger(0);
    private final android.util.LruCache<String, CachedNote> searchTextCache =
            new android.util.LruCache<String, CachedNote>(16 * 1024 * 1024) {
                @Override
                protected int sizeOf(String key, CachedNote value) {
                    if (value == null || value.text == null) return 1;
                    long bytes = (long) value.text.length() * 2L;
                    return (int) Math.max(1L, Math.min(Integer.MAX_VALUE, bytes));
                }
            };
    private volatile String cachedDirTreeRoot = "";
    private volatile long cachedFileListAt = 0L;
    private volatile java.util.List<CachedFileMeta> cachedFileList = java.util.Collections.emptyList();

    private static final class CachedFileMeta {
        final String path;
        final String name;
        final long modified;
        final long size;
        CachedFileMeta(String path, String name, long modified, long size) {
            this.path = path;
            this.name = name;
            this.modified = modified;
            this.size = size;
        }
    }

    private static final class CachedNote {
        final long modified;
        final long size;
        final String text;
        CachedNote(long modified, long size, String text) {
            this.modified = modified;
            this.size = size;
            this.text = text;
        }
    }

    private void invalidateSearchCache(String changedUri) {
        cachedFileListAt = 0L;
        if (changedUri != null) {
            searchTextCache.remove(changedUri);
        } else {
            searchTextCache.evictAll();
            assetUriCache.clear();
        }
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        WebView.enableSlowWholeDocumentDraw();
        requestWindowFeature(Window.FEATURE_NO_TITLE);
        getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        if (!libLoaded) {
            showUnsupportedAbi();
            return;
        }
        try {
            File dataHome = new File(getFilesDir(), "dianmo");
            dataHome.mkdirs();
            android.system.Os.setenv("DIANMO_HOME", dataHome.getAbsolutePath(), true);
        } catch (Throwable ignored) {
        }

        int nightFlags = getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        boolean sysDark = (nightFlags == Configuration.UI_MODE_NIGHT_YES);
        android.content.SharedPreferences p = prefs();
        darkMode = p.contains("lastThemeDark") ? p.getBoolean("lastThemeDark", sysDark) : sysDark;
        String savedStatusBg = p.getString("lastStatusBg", darkMode ? "#232019" : "#F3EFE6");
        String savedPageBg = p.getString("lastPageBg", darkMode ? "#1B1916" : "#FAF8F3");
        // Only prepare native palette and window background before setContentView();
        // touching WindowInsetsController before DecorView is installed crashes on Android 11+ (NPE in PhoneWindow.getInsetsController).
        updateNativePalette(darkMode, savedStatusBg, savedPageBg);
        try {
            getWindow().setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(bgPrimary));
        } catch (Throwable ignored) {
        }

        File notesDir = getNotesDir();
        File defaultFile = new File(notesDir, currentFileName);
        boolean freshNote = !defaultFile.exists();
        if (freshNote) {
            writeFileText(defaultFile, nativeDefaultDoc());
        }
        currentText = readFileText(defaultFile);
        if (currentText.isEmpty() && freshNote) {
            // Only seed the welcome text for a file we just created. Seeding it
            // when an existing note merely failed to read would let the next
            // autosave replace that note with the sample document.
            currentText = nativeDefaultDoc();
        } else if (currentText.startsWith("# 欢迎使用 mdrs")) {
            // the sample shipped before the rename; it was never edited by hand
            currentText = nativeDefaultDoc();
            writeFileText(defaultFile, currentText);
        }

        // The phone build renders the same HTML editor the desktop uses; the
        // parsing stays in Rust behind nativeApi(). The native View UI remains
        // as a fallback if the WebView cannot start.
        //
        // Open the document the user was in last time. Starting over in the
        // built-in note every launch is the phone's version of "landing in the
        // default folder": it is never the file you were reading.
        if (!restoreLastDocument()) {
            try {
                nativeOpen(defaultFile.getAbsolutePath());
            } catch (Throwable ignored) {
            }
        }
        // A phone that has gone through a few updates keeps every downloaded
        // installer and every exported PDF in the cache dir; Android counts all
        // of it as "缓存". Nothing there is needed across launches.
        pruneCache();
        if (!buildWebUi()) {
            buildNativeUi();
            refreshDocument(false);
        } else {
            handleIntent(getIntent());
        }
        applySystemBars(darkMode, savedStatusBg, savedPageBg);
        UpdateDownloadService.setListener(new UpdateDownloadService.Listener() {
            @Override
            public void onProgress(long done, long total, long speedBps, String route) {
                updateProgress(done, total, speedBps, route);
            }

            @Override
            public void onComplete(final File apk, String version) {
                if (activityResumed) {
                    android.app.NotificationManager nm =
                            (android.app.NotificationManager) getSystemService(NOTIFICATION_SERVICE);
                    if (nm != null) nm.cancel(UpdateDownloadService.NOTIF_DONE_ID);
                    openInstaller(apk);
                }
            }

            @Override
            public void onError(String msg) {
                updateFailed(msg);
            }

            @Override
            public void onCancelled() {
                updateCancelled();
            }
        });
        if (prefs().getBoolean("autoUpdateCheck", true)) {
            long last = prefs().getLong("lastUpdateCheck", 0L);
            if (System.currentTimeMillis() - last > 24L * 60 * 60 * 1000) {
                prefs().edit().putLong("lastUpdateCheck", System.currentTimeMillis()).apply();
                checkUpdateInBackground(false);
            }
        }
    }

    // ----- embedded WebView shell -----

    private String readAsset(String name) {
        try (java.io.InputStream in = getAssets().open(name)) {
            java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
            byte[] buf = new byte[8192];
            int n;
            while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
            return new String(out.toByteArray(), StandardCharsets.UTF_8);
        } catch (Exception e) {
            return null;
        }
    }

    private static String mimeOf(String path) {
        if (path.endsWith(".css")) return "text/css";
        if (path.endsWith(".js")) return "application/javascript";
        if (path.endsWith(".woff2")) return "font/woff2";
        if (path.endsWith(".woff")) return "font/woff";
        if (path.endsWith(".html")) return "text/html";
        if (path.endsWith(".svg")) return "image/svg+xml";
        return "application/octet-stream";
    }

    static String jsonEscape(String s) {
        if (s == null) return "";
        // Hand-rolled JSON is only safe if every control character is escaped;
        // a tab or \r inside a file name used to produce a body JSON.parse
        // could not read, and the error then vanished.
        StringBuilder sb = new StringBuilder(s.length() + 8);
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            switch (c) {
                case '"': sb.append("\\\""); break;
                case '\\': sb.append("\\\\"); break;
                case '\n': sb.append("\\n"); break;
                case '\r': sb.append("\\r"); break;
                case '\t': sb.append("\\t"); break;
                case '\b': sb.append("\\b"); break;
                case '\f': sb.append("\\f"); break;
                default:
                    if (c < 0x20 || c == 0x2028 || c == 0x2029) {
                        sb.append(String.format(java.util.Locale.ROOT, "\\u%04x", (int) c));
                    } else {
                        sb.append(c);
                    }
            }
        }
        return sb.toString();
    }

    private String readUriText(Uri uri) throws java.io.IOException {
        try (java.io.InputStream in = getContentResolver().openInputStream(uri)) {
            if (in == null) throw new java.io.IOException("无法打开输入流");
            java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
            byte[] buf = new byte[8192];
            int n;
            while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
            return new String(out.toByteArray(), StandardCharsets.UTF_8);
        }
    }

    private void writeUriText(Uri uri, String text) throws java.io.IOException {
        synchronized (docWriteLock) {
            try (java.io.OutputStream out = getContentResolver().openOutputStream(uri, "wt")) {
                if (out == null) throw new java.io.IOException("无法打开输出流");
                out.write(text.getBytes(StandardCharsets.UTF_8));
            }
        }
        invalidateSearchCache(uri.toString());
    }

    /// True while the activity can still show UI. Async callbacks (download,
    //  update check) outlive rotation/finish and would otherwise touch a dead
    //  window: dismiss() on a stale dialog throws BadTokenException.
    private boolean alive() {
        return !isFinishing() && !isDestroyed();
    }

    /// Show a toast from any thread, ignoring the window if it is already gone.
    private void toast(final String msg) {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (!alive()) return;
                try {
                    Toast.makeText(MainActivity.this, msg, Toast.LENGTH_LONG).show();
                } catch (Throwable ignored) {
                }
            }
        });
    }

    /// Keep the SAF grant across restarts, when the provider offers it.
    //  Providers that only grant once throw a SecurityException here; the
    //  one-shot grant still lets this session read and write the document.
    private void persistPermission(Uri uri, int flags) {
        int take = flags & (Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
        if (take == 0) return;
        try {
            getContentResolver().takePersistableUriPermission(uri, take);
        } catch (Throwable t) {
            android.util.Log.w("mdrs", "persist " + uri + ": " + t);
        }
    }

    /// The file name the user recognises. A content URI's last path segment is
    //  an opaque document id ("primary:notes/a.md"), which used to end up in the
    //  Save-as dialog title and the export default name.
    private String displayNameOf(Uri uri) {
        try (android.database.Cursor c = getContentResolver().query(uri, null, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                int idx = c.getColumnIndex(android.provider.OpenableColumns.DISPLAY_NAME);
                if (idx >= 0) {
                    String n = c.getString(idx);
                    if (n != null && !n.isEmpty()) return n;
                }
            }
        } catch (Throwable ignored) {
        }
        String last = uri.getLastPathSegment();
        if (last == null || last.isEmpty()) return "note.md";
        int cut = Math.max(last.lastIndexOf('/'), last.lastIndexOf(':'));
        if (cut >= 0 && cut + 1 < last.length()) last = last.substring(cut + 1);
        return last;
    }


    /// Directory URIs from the picked tree root down to the parent of `filePath`,
    /// so the sidebar can expand to the open document. Returns [] when the file
    /// is not inside the tree (a note in the app directory, for instance).
    private String pathChainJson(String filePath) {
        org.json.JSONArray out = new org.json.JSONArray();
        String tree = treeRoot();
        if (tree.isEmpty() || filePath == null || !filePath.startsWith("content://")) {
            return "{\"dirs\":[]}";
        }
        try {
            String treeId = DocumentsContract.getTreeDocumentId(Uri.parse(tree));
            String fileId = DocumentsContract.getDocumentId(Uri.parse(filePath));
            if (!fileId.startsWith(treeId + "/")) return "{\"dirs\":[]}";
            String rel = fileId.substring(treeId.length() + 1);
            String[] segs = rel.split("/");
            // every segment except the file itself is a directory level
            StringBuilder id = new StringBuilder(treeId);
            for (int i = 0; i + 1 < segs.length; i++) {
                id.append("/").append(segs[i]);
                out.put(DocumentsContract.buildDocumentUriUsingTree(
                        Uri.parse(tree), id.toString()).toString());
            }
        } catch (Throwable t) {
            return "{\"dirs\":[]}";
        }
        return "{\"dirs\":" + out.toString() + "}";
    }

    /** Load a document the user picked through SAF into the Rust session. */
    /// Reopen the document from the previous session. Returns false (and forgets
    /// it) when the file or its permission is gone, so the caller falls back to
    /// the built-in note.
    private boolean restoreLastDocument() {
        String last = prefs().getString("lastDocUri", "");
        if (last.isEmpty()) return false;
        try {
            Uri uri = Uri.parse(last);
            String text = readUriText(uri);
            currentDocUri = uri;
            currentDocName = displayNameOf(uri);
            nativeOpenTextAt(text, last);
            return true;
        } catch (Throwable t) {
            android.util.Log.w("mdrs", "cannot reopen " + last + ": " + t);
            prefs().edit().remove("lastDocUri").apply();
            return false;
        }
    }

    private void loadPicked(Uri uri) {
        loadPicked(uri, true);
    }

    private void loadPicked(Uri uri, boolean notifyJs) {
        try {
            String text = readUriText(uri);
            currentDocUri = uri;
            currentDocName = displayNameOf(uri);
            nativeOpenTextAt(text, uri.toString());
            prefs().edit().putString("lastDocUri", uri.toString()).apply();
            if (notifyJs) {
                // Called from the JavaBridge thread; WebView methods are UI-thread only.
                runOnUiThread(new Runnable() {
                    @Override public void run() {
                        if (webView != null && alive()) {
                            webView.evaluateJavascript("window.__mdrsPicked && window.__mdrsPicked()", null);
                        }
                    }
                });
            }
        } catch (Throwable t) {
            toast("打开失败：" + t.getMessage());
        }
    }

    private void pickNote() {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        i.setType("*/*");
        i.putExtra(Intent.EXTRA_MIME_TYPES, new String[]{"text/markdown", "text/plain", "text/x-markdown"});
        try {
            startActivityForResult(i, REQ_OPEN);
        } catch (Throwable t) {
            Toast.makeText(this, "找不到文件选择器", Toast.LENGTH_SHORT).show();
        }
    }

    /// The file behind `path` when it lives inside our own directory, else null.
    /// Those notes are written directly; the SAF picker only belongs to buffers
    /// that have no file yet or files we do not own.
    private File privateWritableFile(String path) {
        if (path == null || path.isEmpty() || path.contains("://")) return null;
        try {
            File file = new File(path);
            if (!file.isAbsolute()) return null;
            String base = getFilesDir().getCanonicalPath();
            if (!file.getCanonicalPath().startsWith(base)) return null;
            return file;
        } catch (Throwable t) {
            return null;
        }
    }

    private void pickSaveAs() {
        Intent i = new Intent(Intent.ACTION_CREATE_DOCUMENT);
        i.addCategory(Intent.CATEGORY_OPENABLE);
        i.setType("text/markdown");
        i.putExtra(Intent.EXTRA_TITLE, currentDocName.isEmpty() ? "note.md" : currentDocName);
        try {
            startActivityForResult(i, REQ_SAVE);
        } catch (Throwable t) {
            Toast.makeText(this, "找不到保存对话框", Toast.LENGTH_SHORT).show();
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == REQ_EXPORT_PDF && (resultCode != RESULT_OK || data == null || data.getData() == null)) {
            if (pendingExportPdfFile != null) {
                pendingExportPdfFile.delete();
                pendingExportPdfFile = null;
            }
            if (webView != null) {
                webView.evaluateJavascript("window.__mdrsPdfDone && window.__mdrsPdfDone(false, '已取消')", null);
            }
            return;
        }
        if (requestCode == REQ_EXPORT_BINARY && (resultCode != RESULT_OK || data == null || data.getData() == null)) {
            if (pendingExportBinaryFile != null) {
                pendingExportBinaryFile.delete();
                pendingExportBinaryFile = null;
            }
            if (webView != null) {
                webView.evaluateJavascript("window.__mdrsExportDone && window.__mdrsExportDone(false, '已取消')", null);
            }
            return;
        }
        if (resultCode != RESULT_OK || data == null || data.getData() == null) return;
        Uri uri = data.getData();
        if (requestCode == REQ_EXPORT_BINARY) {
            File binFile = pendingExportBinaryFile;
            String label = pendingExportBinaryLabel == null ? "文件" : pendingExportBinaryLabel;
            pendingExportBinaryFile = null;
            if (binFile == null || !binFile.isFile()) {
                Toast.makeText(this, "导出失败：临时文件不存在", Toast.LENGTH_LONG).show();
                if (webView != null) {
                    webView.evaluateJavascript("window.__mdrsExportDone && window.__mdrsExportDone(false, '临时文件不存在')", null);
                }
                return;
            }
            try (java.io.InputStream in = new FileInputStream(binFile);
                 java.io.OutputStream out = getContentResolver().openOutputStream(uri, "wt")) {
                if (out == null) throw new java.io.IOException("无法打开输出流");
                byte[] buf = new byte[16384];
                int n;
                while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
                String okMsg = "已导出 " + label;
                Toast.makeText(this, okMsg, Toast.LENGTH_SHORT).show();
                if (webView != null) {
                    webView.evaluateJavascript("window.__mdrsExportDone && window.__mdrsExportDone(true, "
                            + org.json.JSONObject.quote(okMsg) + ")", null);
                }
            } catch (Throwable t) {
                String errMsg = "导出 " + label + " 失败：" + (t.getMessage() == null ? "未知错误" : t.getMessage());
                Toast.makeText(this, errMsg, Toast.LENGTH_LONG).show();
                if (webView != null) {
                    webView.evaluateJavascript("window.__mdrsExportDone && window.__mdrsExportDone(false, "
                            + org.json.JSONObject.quote(errMsg) + ")", null);
                }
            } finally {
                binFile.delete();
            }
            return;
        }
        if (requestCode == REQ_EXPORT_PDF) {
            File pdfFile = pendingExportPdfFile;
            pendingExportPdfFile = null;
            if (pdfFile == null || !pdfFile.isFile()) {
                Toast.makeText(this, "导出失败：PDF 临时文件不存在", Toast.LENGTH_LONG).show();
                if (webView != null) {
                    webView.evaluateJavascript("window.__mdrsPdfDone && window.__mdrsPdfDone(false, 'PDF 临时文件不存在')", null);
                }
                return;
            }
            try (java.io.InputStream in = new FileInputStream(pdfFile);
                 java.io.OutputStream out = getContentResolver().openOutputStream(uri, "wt")) {
                if (out == null) throw new java.io.IOException("无法打开输出流");
                byte[] buf = new byte[16384];
                int n;
                while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
                Toast.makeText(this, "已导出 PDF", Toast.LENGTH_SHORT).show();
                if (webView != null) {
                    webView.evaluateJavascript("window.__mdrsPdfDone && window.__mdrsPdfDone(true, '已导出 PDF')", null);
                }
            } catch (Throwable t) {
                Toast.makeText(this, "导出 PDF 失败：" + t.getMessage(), Toast.LENGTH_LONG).show();
                if (webView != null) {
                    webView.evaluateJavascript("window.__mdrsPdfDone && window.__mdrsPdfDone(false, "
                            + org.json.JSONObject.quote(t.getMessage() == null ? "导出 PDF 失败" : t.getMessage()) + ")", null);
                }
            } finally {
                pdfFile.delete();
            }
        } else if (requestCode == REQ_EXPORT) {
            try {
                writeUriText(uri, pendingExportText == null ? "" : pendingExportText);
                Toast.makeText(this, "已导出", Toast.LENGTH_SHORT).show();
                if (webView != null) {
                    webView.evaluateJavascript("window.__mdrsToast && window.__mdrsToast('已导出')", null);
                }
            } catch (Throwable t) {
                Toast.makeText(this, "导出失败：" + t.getMessage(), Toast.LENGTH_LONG).show();
            }
            pendingExportText = null;
        } else if (requestCode == REQ_OPEN) {
            int flags = data.getFlags()
                    & (Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            persistPermission(uri, flags == 0 ? Intent.FLAG_GRANT_READ_URI_PERMISSION : flags);
            loadPicked(uri);
        } else if (requestCode == REQ_TREE) {
            persistPermission(uri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            treeUri = uri;
            invalidateSearchCache(null);
            prefs().edit().putString("treeUri", uri.toString()).apply();
            if (webView != null) {
                webView.evaluateJavascript("window.__mdrsTreeReady && window.__mdrsTreeReady()", null);
            }
        } else if (requestCode == REQ_SAVE) {
            int saveFlags = data.getFlags()
                    & (Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION);
            persistPermission(uri, saveFlags == 0
                    ? Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                    : saveFlags);
            String text = "";
            try {
                org.json.JSONObject boot = new org.json.JSONObject(nativeApi("GET", "/api/boot", ""));
                text = boot.optString("text", "");
            } catch (Exception ignored) {
            }
            try {
                writeUriText(uri, text);
                currentDocUri = uri;
                currentDocName = displayNameOf(uri);
                prefs().edit().putString("lastDocUri", uri.toString()).apply();
                nativeApi("POST", "/api/mark-saved", "{\"path\":\"" + jsonEscape(uri.toString()) + "\"}");
                nativeApi("POST", "/api/draft/discard", "{}");
                if (webView != null) {
                    webView.evaluateJavascript("window.__mdrsPicked && window.__mdrsPicked()", null);
                }
                Toast.makeText(this, "已保存到 " + currentDocName, Toast.LENGTH_SHORT).show();
            } catch (Throwable t) {
                Toast.makeText(this, "保存失败：" + t.getMessage(), Toast.LENGTH_LONG).show();
            }
        }
    }

    // ----- incoming files (ACTION_VIEW / ACTION_SEND) -----

    private void handleIntent(Intent intent) {
        if (intent == null) return;
        String action = intent.getAction();
        if (ACTION_INSTALL_UPDATE.equals(action)) {
            String apkName = intent.getStringExtra(EXTRA_APK_NAME);
            if (apkName != null && !apkName.isEmpty() && !apkName.contains("/") && !apkName.contains("..")) {
                android.app.NotificationManager nm =
                        (android.app.NotificationManager) getSystemService(NOTIFICATION_SERVICE);
                if (nm != null) nm.cancel(UpdateDownloadService.NOTIF_DONE_ID);
                File apk = new File(new File(getCacheDir(), "updates"), apkName);
                if (apk.isFile()) {
                    openInstaller(apk);
                } else {
                    toast("安装包已失效，请重新下载");
                }
            }
            return;
        }
        Uri uri = null;
        if (Intent.ACTION_VIEW.equals(action)) {
            uri = intent.getData();
        } else if (Intent.ACTION_SEND.equals(action)) {
            uri = intent.getParcelableExtra(Intent.EXTRA_STREAM);
            if (uri == null) {
                String shared = intent.getStringExtra(Intent.EXTRA_TEXT);
                if (shared != null && !shared.trim().isEmpty()) {
                    pendingOpenText = shared;
                    flushPendingIntent();
                    return;
                }
            }
        }
        if (uri != null && "content".equalsIgnoreCase(uri.getScheme())) {
            pendingOpenUri = uri;
            flushPendingIntent();
        }
    }

    private void flushPendingIntent() {
        if (webView == null || !webReady) return;
        if (pendingOpenUri != null) {
            Uri uri = pendingOpenUri;
            pendingOpenUri = null;
            loadPicked(uri);
        } else if (pendingOpenText != null) {
            String text = pendingOpenText;
            pendingOpenText = null;
            currentDocUri = null;
            currentDocName = "分享的笔记.md";
            // no URI to remember: this document lives in the session only
            nativeOpenText(text);
            webView.evaluateJavascript("window.__mdrsPicked && window.__mdrsPicked()", null);
        }
    }

    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        if (webView != null) {
            webView.evaluateJavascript("window.__mdrsThemeChanged && window.__mdrsThemeChanged()", null);
        } else {
            final boolean dark = (newConfig.uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
            runOnUiThread(new Runnable() {
                @Override public void run() { applySystemBars(dark, dark ? "#232019" : "#F3EFE6", dark ? "#1B1916" : "#FAF8F3"); }
            });
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleIntent(intent);
    }

    // ----- update check -----

    private static final String REPO = "YouRanxi/dianmo";

    private boolean canInstallPackages() {
        return android.os.Build.VERSION.SDK_INT < 26 || getPackageManager().canRequestPackageInstalls();
    }

    /// Send the user to the "install unknown apps" switch and remember what to
    //  install once they come back (onResume picks it up).
    private void requestInstallPermission(java.io.File apk) {
        pendingInstallFile = apk;
        try {
            startActivity(new Intent(android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.parse("package:" + getPackageName())));
            toast("允许「安装未知应用」后会自动继续");
        } catch (Throwable t) {
            toast("请在系统设置中允许安装未知应用后重试");
        }
    }

    private void ensureNotificationPermission() {
        if (android.os.Build.VERSION.SDK_INT >= 33
                && checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                        != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            try {
                requestPermissions(new String[]{"android.permission.POST_NOTIFICATIONS"}, REQ_NOTIF_PERM);
            } catch (Throwable ignored) {
            }
        }
    }

    private void startBackgroundUpdateDownload(String[] urls, String name, String version, String sha256) {
        ensureNotificationPermission();
        Intent svc = new Intent(this, UpdateDownloadService.class);
        svc.setAction(UpdateDownloadService.ACTION_START);
        svc.putExtra(UpdateDownloadService.EXTRA_URLS, urls);
        svc.putExtra(UpdateDownloadService.EXTRA_NAME, name);
        svc.putExtra(UpdateDownloadService.EXTRA_VERSION, version);
        svc.putExtra(UpdateDownloadService.EXTRA_SHA256, sha256);
        try {
            if (android.os.Build.VERSION.SDK_INT >= 26) {
                startForegroundService(svc);
            } else {
                startService(svc);
            }
        } catch (Throwable t) {
            updateFailed("无法启动后台下载：" + t.getMessage());
        }
    }

    private static String hostOf(String url) {
        return UpdateDownloadService.hostOf(url);
    }

    private static boolean isAllowedUpdateUrl(String url) {
        return UpdateDownloadService.isAllowedUpdateUrl(url);
    }

    private static boolean isGithubOwnedHost(String host) {
        return UpdateDownloadService.isGithubOwnedHost(host);
    }

    /// The version the app reports and compares against releases.
    ///
    /// It used to be the manifest versionName, which drifted from
    /// crates/mdrs/src/version.rs — so "is there an update?" compared a stale
    /// number with the real release tag and offered an update on every launch.
    /// The engine carries the version of the build, so prefer it.
    private String appVersion() {
        try {
            String engine = new org.json.JSONObject(nativeApi("GET", "/api/boot", "")).optString("version", "");
            if (!engine.isEmpty()) return engine;
        } catch (Throwable ignored) {
        }
        try {
            return getPackageManager().getPackageInfo(getPackageName(), 0).versionName;
        } catch (Throwable t) {
            return "0.0.0";
        }
    }

    private static boolean isNewer(String a, String b) {
        // "[.-+]" is an invalid range in Java (. is 0x2E, + is 0x2B); keep the
        // dash last so it is a literal, and split on all three separators
        String[] x = a.split("[.+-]");
        String[] y = b.split("[.+-]");
        int n = Math.max(x.length, y.length);
        for (int i = 0; i < n; i++) {
            int xi = 0, yi = 0;
            try { xi = i < x.length ? Integer.parseInt(x[i]) : 0; } catch (Throwable ignored) {}
            try { yi = i < y.length ? Integer.parseInt(y[i]) : 0; } catch (Throwable ignored) {}
            if (xi != yi) return xi > yi;
        }
        return false;
    }

    private String fetchJsonUrl(String rawUrl) throws Exception {
        HttpURLConnection conn = null;
        try {
            URL url = new URL(rawUrl);
            conn = (HttpURLConnection) url.openConnection();
            conn.setInstanceFollowRedirects(true);
            conn.setConnectTimeout(4500);
            conn.setReadTimeout(5000);
            conn.setRequestProperty("Accept", "application/vnd.github+json");
            conn.setRequestProperty("User-Agent", "dianmo-android");
            int code = conn.getResponseCode();
            if (code != 200) throw new java.io.IOException("HTTP " + code);
            String finalUrl = conn.getURL() != null ? conn.getURL().toString() : rawUrl;
            if (!finalUrl.toLowerCase(java.util.Locale.ROOT).startsWith("https://")) {
                throw new java.io.IOException("不安全的重定向地址");
            }
            java.io.InputStream in = conn.getInputStream();
            ByteArrayOutputStream buf = new ByteArrayOutputStream();
            byte[] chunk = new byte[8192];
            int total = 0;
            int n;
            while ((n = in.read(chunk)) > 0) {
                total += n;
                if (total > 2 * 1024 * 1024) throw new java.io.IOException("响应体积过大");
                buf.write(chunk, 0, n);
            }
            in.close();
            return new String(buf.toByteArray(), StandardCharsets.UTF_8);
        } finally {
            if (conn != null) conn.disconnect();
        }
    }

    /** Blocking release lookup; races CNB domestic mirror (if configured), GitHub, and proxies in parallel. */
    private String fetchUpdateJson() {
        String current = appVersion();
        String direct = "https://api.github.com/repos/" + REPO + "/releases/latest";
        java.util.ArrayList<String> metaUrls = new java.util.ArrayList<String>();
        String cnbLatest = UpdateDownloadService.cnbLatestJsonUrl();
        if (!cnbLatest.isEmpty()) metaUrls.add(cnbLatest);
        metaUrls.add(direct);
        for (String m : UpdateDownloadService.UPDATE_MIRRORS) {
            metaUrls.add(m + direct);
        }

        final java.util.concurrent.atomic.AtomicReference<String> bodyRef = new java.util.concurrent.atomic.AtomicReference<String>();
        final java.util.concurrent.atomic.AtomicReference<String> srcRef = new java.util.concurrent.atomic.AtomicReference<String>("github");
        final java.util.concurrent.atomic.AtomicReference<String> errRef = new java.util.concurrent.atomic.AtomicReference<String>("网络不可用");
        final java.util.concurrent.CountDownLatch winner = new java.util.concurrent.CountDownLatch(1);
        final java.util.concurrent.CountDownLatch allDone = new java.util.concurrent.CountDownLatch(metaUrls.size());

        for (final String url : metaUrls) {
            new Thread(new Runnable() {
                @Override public void run() {
                    try {
                        String resp = fetchJsonUrl(url);
                        if (resp != null && !resp.isEmpty() && resp.trim().startsWith("{")) {
                            if (bodyRef.compareAndSet(null, resp)) {
                                if (!cnbLatest.isEmpty() && url.equals(cnbLatest)) {
                                    srcRef.set("cnb");
                                }
                                winner.countDown();
                            }
                        }
                    } catch (Throwable t) {
                        if (t.getMessage() != null && !t.getMessage().isEmpty()) {
                            errRef.compareAndSet("网络不可用", t.getMessage());
                        }
                    } finally {
                        allDone.countDown();
                    }
                }
            }, "mdrs-upd-chk").start();
        }
        try {
            if (!winner.await(5500L, java.util.concurrent.TimeUnit.MILLISECONDS)) {
                allDone.await(1500L, java.util.concurrent.TimeUnit.MILLISECONDS);
            }
        } catch (InterruptedException ignored) {
        }

        String body = bodyRef.get();
        String lastErr = errRef.get();
        if (body == null || body.isEmpty()) {
            android.util.Log.w("dianmo", "update failed: " + lastErr);
            try {
                return new org.json.JSONObject().put("current", current)
                        .put("error", lastErr).toString();
            } catch (Exception ignored) {
                return "{\"current\":\"" + current + "\"}";
            }
        }
        try {
            org.json.JSONObject v = new org.json.JSONObject(body);
            String latest = v.optString("tag_name", "").replaceFirst("^v", "");
            String apk = "";
            String sha = "";
            // Two APK flavours can be published side by side with the same
            // version and signature: a universal build (arm64-v8a, armeabi-v7a,
            // x86_64, x86) and a smaller arm64-only build whose name carries
            // "slim-arm64" / "arm64". Older clients take the first .apk listed;
            // the slim name sorts after the universal one on purpose.
            String universalApk = "", universalSha = "";
            String arm64Apk = "", arm64Sha = "";
            org.json.JSONArray assets = v.optJSONArray("assets");
            String trustedAssetPrefix = "https://github.com/" + REPO + "/releases/download/";
            String trustedCnbPrefix = UpdateDownloadService.cnbDownloadPrefix();
            String trustedPagePrefix = "https://github.com/" + REPO + "/";
            String trustedCnbPagePrefix = UpdateDownloadService.cnbReleasePageUrl();
            for (int i = 0; assets != null && i < assets.length(); i++) {
                org.json.JSONObject a = assets.getJSONObject(i);
                String u = a.optString("browser_download_url", "");
                boolean trusted = u.startsWith(trustedAssetPrefix)
                        || (!trustedCnbPrefix.isEmpty() && u.startsWith(trustedCnbPrefix));
                if (!u.endsWith(".apk") || !trusted) continue;
                // GitHub / latest.json reports "sha256:<hex>" per asset; without it a
                // mirrored download cannot be verified
                String assetSha = a.optString("digest", "").replaceFirst("^sha256:", "");
                String lower = u.toLowerCase(java.util.Locale.ROOT);
                boolean arm64Only = lower.contains("arm64") || lower.contains("aarch64");
                if (arm64Only) {
                    if (arm64Apk.isEmpty()) { arm64Apk = u; arm64Sha = assetSha; }
                } else if (universalApk.isEmpty()) {
                    universalApk = u; universalSha = assetSha;
                }
            }
            boolean deviceHasArm64 = false;
            for (String abi : android.os.Build.SUPPORTED_ABIS) {
                if ("arm64-v8a".equals(abi)) { deviceHasArm64 = true; break; }
            }
            // A phone that can run the arm64 build downloads about 60% less;
            // everything else (32-bit ARM, x86, unknown) takes the universal one.
            if (deviceHasArm64 && !arm64Apk.isEmpty()) {
                apk = arm64Apk; sha = arm64Sha;
            } else if (!universalApk.isEmpty()) {
                apk = universalApk; sha = universalSha;
            } else {
                apk = arm64Apk; sha = arm64Sha;
            }
            String htmlUrl = v.optString("html_url", "");
            boolean trustedPage = htmlUrl.startsWith(trustedPagePrefix)
                    || (!trustedCnbPagePrefix.isEmpty() && htmlUrl.startsWith(trustedCnbPagePrefix));
            if (!trustedPage) {
                htmlUrl = "https://github.com/" + REPO + "/releases";
            }
            android.util.Log.i("dianmo", "update: latest=" + latest + " current=" + current + " source=" + srcRef.get());
            org.json.JSONObject out = new org.json.JSONObject();
            out.put("current", current);
            out.put("latest", latest);
            out.put("hasUpdate", isNewer(latest, current));
            out.put("url", htmlUrl);
            // Canonical GitHub URL if asset came from CNB latest.json
            String ghApk = apk;
            String cnbApk = "";
            if (!trustedCnbPrefix.isEmpty() && apk.startsWith(trustedCnbPrefix)) {
                cnbApk = apk;
                ghApk = trustedAssetPrefix + apk.substring(trustedCnbPrefix.length());
            } else {
                cnbApk = UpdateDownloadService.cnbMirrorOfGithubAsset(apk);
            }
            out.put("apk", ghApk);
            out.put("apkSha256", sha);
            org.json.JSONArray mirrors = new org.json.JSONArray();
            if (!cnbApk.isEmpty()) mirrors.put(cnbApk);
            for (String m : UpdateDownloadService.UPDATE_MIRRORS) {
                if (!ghApk.isEmpty()) mirrors.put(m + ghApk);
            }
            out.put("apkMirrors", mirrors);
            out.put("notes", v.optString("body", ""));
            out.put("source", srcRef.get());
            return out.toString();
        } catch (Throwable t) {
            android.util.Log.e("dianmo", "update parse failed", t);
            try {
                return new org.json.JSONObject().put("current", current)
                        .put("error", t.getMessage() == null ? "响应解析失败" : t.getMessage()).toString();
            } catch (Exception ignored) {
                return "{\"current\":\"" + current + "\"}";
            }
        }
    }

    private void checkUpdateInBackground(final boolean manual) {
        new Thread(new Runnable() {
            @Override
            public void run() {
                final String json = fetchUpdateJson();
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        if (!alive()) return;
                        if (manual && webView != null) {
                            webView.evaluateJavascript("window.__mdrsUpdateResult && window.__mdrsUpdateResult("
                                    + org.json.JSONObject.quote(json) + ")", null);
                            return;
                        }
                        try {
                            org.json.JSONObject j = new org.json.JSONObject(json);
                            if (j.optBoolean("hasUpdate")) showUpdateDialog(j);
                        } catch (Throwable ignored) {
                        }
                    }
                });
            }
        }).start();
    }

    private void showUpdateDialog(final org.json.JSONObject j) {
        final String page = j.optString("url", "https://github.com/" + REPO + "/releases");
        final String apkUrl = j.optString("apk", "");
        final String latest = j.optString("latest");
        final String sha256 = j.optString("apkSha256", "");
        final org.json.JSONArray mirrorArr = j.optJSONArray("apkMirrors");
        String notes = j.optString("notes", "");
        if (notes.length() > 400) notes = notes.substring(0, 400) + "…";
        AlertDialog.Builder b = new AlertDialog.Builder(this)
                .setView(dialogBody("有新版本 " + latest, dialogText(notes.isEmpty() ? "当前版本 " + appVersion() : notes)))
                .setNegativeButton("稍后", null);
        if (!apkUrl.isEmpty()) {
            b.setPositiveButton("下载并安装", new DialogInterface.OnClickListener() {
                @Override
                public void onClick(DialogInterface dialog, int which) {
                    ArrayList<String> candidates = new ArrayList<String>();
                    boolean hasHash = sha256 != null && !sha256.trim().isEmpty();
                    if (hasHash && mirrorArr != null) {
                        for (int i = 0; i < mirrorArr.length(); i++) {
                            String m = mirrorArr.optString(i, "");
                            if (!m.isEmpty()) candidates.add(m);
                        }
                    }
                    candidates.add(apkUrl);
                    if (!hasHash && mirrorArr != null) {
                        for (int i = 0; i < mirrorArr.length(); i++) {
                            String m = mirrorArr.optString(i, "");
                            if (!m.isEmpty()) candidates.add(m);
                        }
                    }
                    String name = "dianmo-" + (latest == null || latest.isEmpty() ? "latest" : latest) + ".apk";
                    startBackgroundUpdateDownload(
                            candidates.toArray(new String[0]), name, latest, sha256);
                    toast("已开始后台下载，可在通知栏查看进度");
                }
            });
            b.setNeutralButton("浏览器打开", new DialogInterface.OnClickListener() {
                @Override
                public void onClick(DialogInterface dialog, int which) {
                    openUrl(page);
                }
            });
        } else {
            b.setPositiveButton("打开下载页", new DialogInterface.OnClickListener() {
                @Override
                public void onClick(DialogInterface dialog, int which) {
                    openUrl(page);
                }
            });
        }
        showStyledDialog(b.create(), null);
    }

    private void openUrl(String url) {
        launchExternal(url);
    }

    // ----- folder access (SAF tree) -----

    private android.content.SharedPreferences prefs() {
        return getSharedPreferences("mdrs", MODE_PRIVATE);
    }

    private String treeRoot() {
        if (treeUri == null) {
            String saved = prefs().getString("treeUri", "");
            if (!saved.isEmpty()) treeUri = Uri.parse(saved);
        }
        return treeUri == null ? "" : treeUri.toString();
    }

    private void pickFolder() {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION
                | Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION);
        try {
            startActivityForResult(i, REQ_TREE);
        } catch (Throwable t) {
            Toast.makeText(this, "找不到文件夹选择器", Toast.LENGTH_SHORT).show();
        }
    }

    private static final String[] ATTACHMENT_DIR_NAMES = new String[]{
            "attachment", "assets", "attachments", "images", "img", "media", "attchment"
    };

    private static boolean isMarkdownName(String name) {
        String n = name.toLowerCase();
        return n.endsWith(".md") || n.endsWith(".markdown") || n.endsWith(".mdown") || n.endsWith(".txt");
    }

    private static boolean isAttachmentDirName(String name) {
        if (name == null) return false;
        for (String d : ATTACHMENT_DIR_NAMES) {
            if (d.equalsIgnoreCase(name)) return true;
        }
        return false;
    }

    private static String decodePercentUtf8(String s) {
        if (s == null) return "";
        if (s.indexOf('%') < 0) return s;
        java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream(s.length());
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c == '%' && i + 2 < s.length()) {
                int hi = Character.digit(s.charAt(i + 1), 16);
                int lo = Character.digit(s.charAt(i + 2), 16);
                if (hi >= 0 && lo >= 0) {
                    out.write((hi << 4) | lo);
                    i += 2;
                    continue;
                }
            }
            byte[] utf = String.valueOf(c).getBytes(StandardCharsets.UTF_8);
            out.write(utf, 0, utf.length);
        }
        return new String(out.toByteArray(), StandardCharsets.UTF_8);
    }

    private static String sanitizeSingleSegment(String raw) {
        if (raw == null) return null;
        String s = raw.trim();
        while (s.startsWith("/") || s.startsWith("\\")) s = s.substring(1);
        while (s.endsWith("/") || s.endsWith("\\")) s = s.substring(0, s.length() - 1);
        if (s.isEmpty() || ".".equals(s) || "..".equals(s)) return null;
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c < 0x20 || c == '/' || c == '\\' || c == ':' || c == '*' || c == '?'
                    || c == '"' || c == '<' || c == '>' || c == '|') {
                return null;
            }
        }
        return s;
    }

    private static String sanitizeImageStem(String raw) {
        if (raw == null) return "";
        StringBuilder sb = new StringBuilder();
        String trimmed = raw.trim();
        for (int i = 0; i < trimmed.length(); i++) {
            char c = trimmed.charAt(i);
            if (c < 0x20 || c == '/' || c == '\\' || c == ':' || c == '*' || c == '?'
                    || c == '"' || c == '<' || c == '>' || c == '|') {
                sb.append('-');
            } else {
                sb.append(c);
            }
        }
        String s = sb.toString();
        int start = 0;
        int end = s.length();
        while (start < end && (s.charAt(start) == ' ' || s.charAt(start) == '.')) start++;
        while (end > start && (s.charAt(end - 1) == ' ' || s.charAt(end - 1) == '.')) end--;
        return s.substring(start, end);
    }

    private String querySafDisplayName(Uri uri) {
        if (uri == null) return "";
        Cursor c = null;
        try {
            c = getContentResolver().query(uri, new String[]{DocumentsContract.Document.COLUMN_DISPLAY_NAME}, null, null, null);
            if (c != null && c.moveToFirst()) {
                String n = c.getString(0);
                if (n != null) return n;
            }
        } catch (Throwable ignored) {
        } finally {
            if (c != null) c.close();
        }
        String seg = uri.getLastPathSegment();
        if (seg != null) {
            int slash = seg.lastIndexOf('/');
            if (slash >= 0 && slash + 1 < seg.length()) return seg.substring(slash + 1);
            int colon = seg.lastIndexOf(':');
            if (colon >= 0 && colon + 1 < seg.length()) return seg.substring(colon + 1);
            return seg;
        }
        return "";
    }

    private static String mimeOfName(String name, boolean isDir) {
        return isDir ? "dir" : (name.toLowerCase().endsWith(".md") ? "md" : "txt");
    }

    private String docIdForPath(Uri treeDoc, String tree, String path) {
        if (path == null || path.isEmpty() || path.equals(tree)) {
            return DocumentsContract.getTreeDocumentId(treeDoc);
        }
        Uri u = Uri.parse(path);
        try {
            return DocumentsContract.getDocumentId(u);
        } catch (IllegalArgumentException e) {
            return DocumentsContract.getTreeDocumentId(u);
        }
    }

    private String listDirJson(String path) {
        return listDirJson(path, false);
    }

    /** Children of a tree document, shaped like the desktop /api/fs/list reply. */
    private String listDirJson(String path, boolean includeImages) {
        String tree = treeRoot();
        if (tree.isEmpty()) return "{\"dirs\":[],\"files\":[],\"error\":\"还没有选择文件夹\"}";
        Uri treeDoc = Uri.parse(tree);
        String docId;
        try {
            docId = docIdForPath(treeDoc, tree, path);
        } catch (Throwable t) {
            return "{\"dirs\":[],\"files\":[],\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
        }
        Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(treeDoc, docId);
        java.util.List<org.json.JSONObject> dirs = new java.util.ArrayList<>();
        java.util.List<org.json.JSONObject> files = new java.util.ArrayList<>();
        Cursor c = null;
        try {
            c = getContentResolver().query(children, new String[]{
                    DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                    DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                    DocumentsContract.Document.COLUMN_MIME_TYPE,
                    DocumentsContract.Document.COLUMN_LAST_MODIFIED,
                    DocumentsContract.Document.COLUMN_SIZE
            }, null, null, null);
            while (c != null && c.moveToNext()) {
                String id = c.getString(0);
                String name = c.getString(1);
                String mime = c.getString(2);
                boolean isDir = DocumentsContract.Document.MIME_TYPE_DIR.equals(mime);
                if (name == null || name.startsWith(".")) continue;
                boolean isImg = !isDir && imageMimeOf(name) != null;
                if (!isDir && !isMarkdownName(name) && !(includeImages && isImg)) continue;
                org.json.JSONObject o = new org.json.JSONObject();
                o.put("name", name);
                o.put("path", DocumentsContract.buildDocumentUriUsingTree(treeDoc, id).toString());
                o.put("docId", id);
                o.put("is_dir", isDir);
                if (isImg) o.put("is_image", true);
                o.put("size", c.isNull(4) ? 0 : c.getLong(4));
                o.put("modified", c.isNull(3) ? 0 : c.getLong(3) / 1000);
                (isDir ? dirs : files).add(o);
            }
        } catch (Throwable t) {
            return "{\"dirs\":[],\"files\":[],\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
        } finally {
            if (c != null) c.close();
        }
        sortByName(dirs);
        sortByName(files);
        org.json.JSONObject out = new org.json.JSONObject();
        try {
            // the canonical identity of this folder, not just what the caller
            // passed in: the same directory has several URI spellings and the
            // page keys its cache by string
            String canon = path == null ? "" : path;
            try {
                canon = DocumentsContract.buildDocumentUriUsingTree(treeDoc, docId).toString();
            } catch (Throwable ignored) {
            }
            out.put("path", canon);
            out.put("reqPath", path == null ? "" : path);
            out.put("dirs", new org.json.JSONArray(dirs));
            out.put("files", new org.json.JSONArray(files));
        } catch (Exception ignored) {
        }
        return out.toString();
    }

    private static void sortByName(java.util.List<org.json.JSONObject> list) {
        java.util.Collections.sort(list, new java.util.Comparator<org.json.JSONObject>() {
            @Override
            public int compare(org.json.JSONObject a, org.json.JSONObject b) {
                return a.optString("name").compareToIgnoreCase(b.optString("name"));
            }
        });
    }

    /** Depth-first markdown search under the picked folder (bounded). */
    private String findJson(String root) {
        String tree = treeRoot();
        if (tree.isEmpty()) return "{\"files\":[]}";
        org.json.JSONArray found = new org.json.JSONArray();
        java.util.ArrayDeque<String> stack = new java.util.ArrayDeque<>();
        stack.push(root == null || root.isEmpty() ? "" : root);
        int seen = 0;
        while (!stack.isEmpty() && seen < 400 && found.length() < 200) {
            String dir = stack.pop();
            try {
                org.json.JSONObject listing = new org.json.JSONObject(listDirJson(dir));
                org.json.JSONArray dirs = listing.optJSONArray("dirs");
                org.json.JSONArray files = listing.optJSONArray("files");
                for (int i = 0; files != null && i < files.length(); i++) {
                    found.put(files.getJSONObject(i));
                    seen++;
                }
                for (int i = 0; dirs != null && i < dirs.length(); i++) {
                    stack.push(dirs.getJSONObject(i).optString("path"));
                    seen++;
                }
            } catch (Exception ignored) {
            }
        }
        return "{\"files\":" + found.toString() + "}";
    }

    private static int findLiteralInStr(String hay, String needle, int from, boolean caseSensitive) {
        if (caseSensitive) return hay.indexOf(needle, from);
        int nLen = needle.length();
        int limit = hay.length() - nLen;
        if (limit < from) return -1;
        if (nLen == 0) return from;
        char c0L = Character.toLowerCase(needle.charAt(0));
        char c0U = Character.toUpperCase(needle.charAt(0));
        for (int i = from; i <= limit; i++) {
            char ch = hay.charAt(i);
            if ((ch == c0L || ch == c0U || Character.toLowerCase(ch) == c0L)
                    && hay.regionMatches(true, i, needle, 0, nLen)) {
                return i;
            }
        }
        return -1;
    }

    private java.util.List<CachedFileMeta> listVaultFilesCached(String startRoot, int reqId) {
        long now = android.os.SystemClock.uptimeMillis();
        if (startRoot.equals(cachedDirTreeRoot) && (now - cachedFileListAt) < 12000L) {
            return cachedFileList;
        }
        Uri treeDoc = Uri.parse(treeRoot());
        java.util.List<CachedFileMeta> out = new java.util.ArrayList<>();
        java.util.ArrayDeque<String> stack = new java.util.ArrayDeque<>();
        stack.push(startRoot);
        while (!stack.isEmpty() && out.size() < 800) {
            if (reqId > 0 && latestSearchReqId.get() != reqId) return null;
            String dir = stack.pop();
            String docId;
            try {
                docId = docIdForPath(treeDoc, treeRoot(), dir);
            } catch (Throwable ignored) {
                continue;
            }
            Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(treeDoc, docId);
            java.util.List<String> subDirs = new java.util.ArrayList<>();
            Cursor c = null;
            try {
                c = getContentResolver().query(children, new String[]{
                        DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                        DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                        DocumentsContract.Document.COLUMN_MIME_TYPE,
                        DocumentsContract.Document.COLUMN_LAST_MODIFIED,
                        DocumentsContract.Document.COLUMN_SIZE
                }, null, null, null);
                while (c != null && c.moveToNext()) {
                    if (reqId > 0 && latestSearchReqId.get() != reqId) return null;
                    String id = c.getString(0);
                    String name = c.getString(1);
                    String mime = c.getString(2);
                    if (name == null || name.startsWith(".")) continue;
                    boolean isDir = DocumentsContract.Document.MIME_TYPE_DIR.equals(mime);
                    if (isDir) {
                        if (isAttachmentDirName(name)) {
                            continue;
                        }
                        subDirs.add(DocumentsContract.buildDocumentUriUsingTree(treeDoc, id).toString());
                    } else if (isMarkdownName(name)) {
                        long mod = c.isNull(3) ? 0L : c.getLong(3);
                        long sz = c.isNull(4) ? -1L : c.getLong(4);
                        String path = DocumentsContract.buildDocumentUriUsingTree(treeDoc, id).toString();
                        out.add(new CachedFileMeta(path, name, mod, sz));
                        if (out.size() >= 800) break;
                    }
                }
            } catch (Throwable ignored) {
            } finally {
                if (c != null) c.close();
            }
            for (int i = subDirs.size() - 1; i >= 0; i--) {
                stack.push(subDirs.get(i));
            }
        }
        cachedDirTreeRoot = startRoot;
        cachedFileList = out;
        cachedFileListAt = android.os.SystemClock.uptimeMillis();
        return out;
    }

    /** Full-text markdown search across the authorized SAF folder tree. */
    private String searchAllJson(org.json.JSONObject body) {
        return searchAllJson(body, 0);
    }

    private String searchAllJson(org.json.JSONObject body, int reqId) {
        String q = body.optString("q", "");
        if (q.isEmpty()) return "{\"root\":\"\",\"files\":[]}";
        String tree = treeRoot();
        String reqRoot = body.optString("root", "");
        if (tree.isEmpty()) {
            return "{\"error\":\"请先在文件面板打开一个文件夹\"}";
        }
        String startRoot = reqRoot.startsWith("content://") ? reqRoot : tree;

        boolean caseSensitive = body.optBoolean("case", false);
        boolean wholeWord = body.optBoolean("word", false);
        boolean isRegex = body.optBoolean("regex", false);
        int limit = Math.max(1, Math.min(500, body.optInt("limit", 200)));
        int perFile = Math.max(1, Math.min(50, body.optInt("perFile", 5)));

        final boolean fastLiteral = !isRegex && !wholeWord;
        final java.util.regex.Pattern pat;
        if (fastLiteral) {
            pat = null;
        } else {
            int flags = caseSensitive
                    ? 0
                    : (java.util.regex.Pattern.CASE_INSENSITIVE | java.util.regex.Pattern.UNICODE_CASE);
            String expr = isRegex ? q : java.util.regex.Pattern.quote(q);
            if (wholeWord && !isRegex) {
                expr = "(?<![\\p{L}\\p{N}_])" + expr + "(?![\\p{L}\\p{N}_])";
            }
            try {
                pat = java.util.regex.Pattern.compile(expr, flags);
            } catch (java.util.regex.PatternSyntaxException e) {
                return "{\"error\":\"正则表达式无效：" + jsonEscape(e.getDescription()) + "\"}";
            }
        }

        java.util.List<CachedFileMeta> allFiles = listVaultFilesCached(startRoot, reqId);
        if (allFiles == null) {
            return "{\"cancelled\":true,\"root\":\"" + jsonEscape(startRoot) + "\",\"files\":[]}";
        }

        java.util.List<org.json.JSONObject> matchedFiles = new java.util.ArrayList<>();
        int totalStoredHits = 0;
        int qLen = q.length();

        for (int fi = 0; fi < allFiles.size() && totalStoredHits < limit; fi++) {
            if (reqId > 0 && latestSearchReqId.get() != reqId) {
                return "{\"cancelled\":true,\"root\":\"" + jsonEscape(startRoot) + "\",\"files\":[]}";
            }
            CachedFileMeta meta = allFiles.get(fi);
            if (meta.size > 2L * 1024L * 1024L) continue;

            CachedNote cached = searchTextCache.get(meta.path);
            String text;
            if (cached != null && meta.modified > 0 && cached.modified == meta.modified && cached.size == meta.size) {
                text = cached.text;
            } else {
                try {
                    text = readUriText(Uri.parse(meta.path));
                } catch (Throwable ignored) {
                    continue;
                }
                if (text.length() <= 256_000) {
                    searchTextCache.put(meta.path, new CachedNote(meta.modified, meta.size, text));
                }
            }

            if (fastLiteral) {
                if (findLiteralInStr(text, q, 0, caseSensitive) < 0) continue;
            } else {
                if (!pat.matcher(text).find()) continue;
            }

            org.json.JSONArray hits = new org.json.JSONArray();
            int fileTotal = 0;
            int lineStart = 0;
            int li = 0;
            int textLen = text.length();
            while (lineStart <= textLen) {
                int nl = text.indexOf('\n', lineStart);
                int rawEnd = nl >= 0 ? nl : textLen;
                int lineEnd = (rawEnd > lineStart && text.charAt(rawEnd - 1) == '\r') ? rawEnd - 1 : rawEnd;
                String lineStr = text.substring(lineStart, lineEnd);

                if (fastLiteral) {
                    int from = 0;
                    while (from <= lineStr.length() - qLen) {
                        int pos = findLiteralInStr(lineStr, q, from, caseSensitive);
                        if (pos < 0) break;
                        int end = pos + qLen;
                        fileTotal++;
                        if (hits.length() < perFile && totalStoredHits < limit) {
                            int bStart = Math.max(0, pos - 60);
                            int aEnd = Math.min(lineStr.length(), end + 60);
                            org.json.JSONObject hit = new org.json.JSONObject();
                            try {
                                hit.put("line", li);
                                hit.put("col", pos);
                                hit.put("before", lineStr.substring(bStart, pos));
                                hit.put("matched", lineStr.substring(pos, end));
                                hit.put("after", lineStr.substring(end, aEnd));
                                hits.put(hit);
                                totalStoredHits++;
                            } catch (Throwable ignored) {}
                        }
                        from = end;
                    }
                } else {
                    java.util.regex.Matcher m = pat.matcher(lineStr);
                    while (m.find()) {
                        fileTotal++;
                        if (hits.length() < perFile && totalStoredHits < limit) {
                            int start = m.start();
                            int end = m.end();
                            int bStart = Math.max(0, start - 60);
                            int aEnd = Math.min(lineStr.length(), end + 60);
                            org.json.JSONObject hit = new org.json.JSONObject();
                            try {
                                hit.put("line", li);
                                hit.put("col", start);
                                hit.put("before", lineStr.substring(bStart, start));
                                hit.put("matched", lineStr.substring(start, end));
                                hit.put("after", lineStr.substring(end, aEnd));
                                hits.put(hit);
                                totalStoredHits++;
                            } catch (Throwable ignored) {}
                        }
                        if (m.end() == m.start()) break;
                    }
                }
                if (nl < 0) break;
                lineStart = nl + 1;
                li++;
            }

            if (fileTotal > 0) {
                try {
                    org.json.JSONObject entry = new org.json.JSONObject();
                    entry.put("path", meta.path);
                    entry.put("name", meta.name);
                    entry.put("hits", hits);
                    entry.put("total", fileTotal);
                    entry.put("truncated", fileTotal > perFile);
                    matchedFiles.add(entry);
                } catch (Throwable ignored) {}
            }
        }

        java.util.Collections.sort(matchedFiles, new java.util.Comparator<org.json.JSONObject>() {
            @Override
            public int compare(org.json.JSONObject a, org.json.JSONObject b) {
                int cmp = Integer.compare(b.optInt("total", 0), a.optInt("total", 0));
                if (cmp != 0) return cmp;
                return a.optString("name").compareToIgnoreCase(b.optString("name"));
            }
        });

        org.json.JSONArray arr = new org.json.JSONArray();
        for (org.json.JSONObject mf : matchedFiles) arr.put(mf);
        try {
            org.json.JSONObject res = new org.json.JSONObject();
            res.put("root", startRoot);
            res.put("files", arr);
            return res.toString();
        } catch (Throwable t) {
            return "{\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
        }
    }

    /// True for a URI the user actually granted: a child of the folder tree they
    /// picked, or the document that is open right now. Everything the bridge
    /// mutates is checked against this, so a page cannot rename or delete some
    /// unrelated document it happens to name.
    private boolean isKnownDocument(Uri uri) {
        if (uri == null) return false;
        Uri openDoc = currentDocUri;
        if (openDoc != null && openDoc.toString().equals(uri.toString())) return true;
        String tree = treeRoot();
        if (tree.isEmpty()) return false;
        String s = uri.toString();
        return s.equals(tree) || s.startsWith(tree + "/");
    }

    private String createTreeItemJson(String dirPath, String name, boolean isDir) {
        String tree = treeRoot();
        if (tree.isEmpty()) return "{\"error\":\"还没有选择文件夹\"}";
        String clean = name == null ? "" : name.trim();
        if (clean.isEmpty() || clean.contains("/") || clean.contains("\\") || "..".equals(clean) || ".".equals(clean)) {
            return "{\"error\":\"名称无效\"}";
        }
        if (!isDir && !isMarkdownName(clean)) clean = clean + ".md";
        try {
            Uri treeDoc = Uri.parse(tree);
            String parentId = docIdForPath(treeDoc, tree, dirPath);
            Uri parentUri = DocumentsContract.buildDocumentUriUsingTree(treeDoc, parentId);
            String mime = isDir ? DocumentsContract.Document.MIME_TYPE_DIR : "text/markdown";
            Uri created = DocumentsContract.createDocument(getContentResolver(), parentUri, mime, clean);
            if (created == null) return "{\"error\":\"创建失败\"}";
            org.json.JSONObject out = new org.json.JSONObject();
            out.put("path", created.toString());
            return out.toString();
        } catch (Throwable t) {
            return "{\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
        }
    }

    /// Move a document into another folder of the same tree.
    ///
    /// \`DocumentsContract.moveDocument\` is optional for providers: the
    /// external-storage and downloads providers implement it, a few third-party
    /// ones refuse. The failure is reported instead of pretending it worked.
    private String moveTreeItemJson(String srcPath, String dirPath) {
        if (srcPath == null || srcPath.isEmpty() || dirPath == null || dirPath.isEmpty()) {
            return "{\"error\":\"路径无效\"}";
        }
        try {
            String tree = treeRoot();
            if (tree.isEmpty()) return "{\"error\":\"还没有选择文件夹\"}";
            Uri treeDoc = Uri.parse(tree);
            Uri src = Uri.parse(srcPath);
            String targetId = docIdForPath(treeDoc, tree, dirPath);
            Uri target = DocumentsContract.buildDocumentUriUsingTree(treeDoc, targetId);
            if (!isKnownDocument(src) || !isKnownDocument(target)) {
                return "{\"error\":\"路径不在已授权的文件夹内\"}";
            }
            String srcId = DocumentsContract.getDocumentId(src);
            if (isDocIdInsideRoot(srcId, targetId)) {
                return "{\"error\":\"不能移动到自身或其子目录\"}";
            }
            String rootDocId = DocumentsContract.getTreeDocumentId(treeDoc);
            String parentId = parentDocIdOfId(rootDocId, srcId);
            if (parentId == null) parentId = rootDocId;
            if (parentId.equals(targetId)) {
                org.json.JSONObject out = new org.json.JSONObject();
                out.put("path", srcPath);
                return out.toString();
            }
            Uri srcParent = DocumentsContract.buildDocumentUriUsingTree(treeDoc, parentId);
            Uri moved = DocumentsContract.moveDocument(getContentResolver(), src, srcParent, target);
            if (moved == null) return "{\"error\":\"移动失败\"}";
            assetUriCache.clear();
            updateActiveSafAfterRelocate(treeDoc, src, moved, null);
            org.json.JSONObject out = new org.json.JSONObject();
            out.put("path", moved.toString());
            return out.toString();
        } catch (Throwable t) {
            return "{\"error\":\"该位置不支持移动：" + jsonEscape(t.getMessage()) + "\"}";
        }
    }

    private void updateActiveSafAfterRelocate(Uri treeDoc, Uri oldBase, Uri newBase, String fallbackName) {
        if (currentDocUri == null) return;
        if (sameSafDoc(currentDocUri, oldBase)) {
            String oldStr = currentDocUri.toString();
            currentDocUri = newBase;
            String actual = querySafDisplayName(newBase);
            if (actual != null && !actual.isEmpty()) {
                currentDocName = actual;
            } else if (fallbackName != null && !fallbackName.isEmpty()) {
                currentDocName = fallbackName;
            } else {
                currentDocName = displayNameOf(newBase);
            }
            prefs().edit().putString("lastDocUri", newBase.toString()).apply();
            nativeApi("POST", "/api/repath", "{\"oldPath\":\"" + jsonEscape(oldStr) + "\",\"newPath\":\"" + jsonEscape(newBase.toString()) + "\"}");
            return;
        }
        if (treeDoc != null && isSafDescendantOrSame(currentDocUri, oldBase)) {
            String oldStr = currentDocUri.toString();
            try {
                String oldBaseId = DocumentsContract.getDocumentId(oldBase);
                String newBaseId = DocumentsContract.getDocumentId(newBase);
                String curId = DocumentsContract.getDocumentId(currentDocUri);
                String suffix = curId.substring(oldBaseId.length());
                String rebasedId = (newBaseId.endsWith("/") && suffix.startsWith("/"))
                        ? newBaseId + suffix.substring(1)
                        : (!newBaseId.endsWith("/") && !suffix.isEmpty() && !suffix.startsWith("/"))
                                ? newBaseId + "/" + suffix
                                : newBaseId + suffix;
                Uri rebased = DocumentsContract.buildDocumentUriUsingTree(treeDoc, rebasedId);
                String probeName = querySafDisplayName(rebased);
                if (probeName != null && !probeName.isEmpty()) {
                    currentDocUri = rebased;
                    currentDocName = probeName;
                    prefs().edit().putString("lastDocUri", rebased.toString()).apply();
                    nativeApi("POST", "/api/repath", "{\"oldPath\":\"" + jsonEscape(oldStr) + "\",\"newPath\":\"" + jsonEscape(rebased.toString()) + "\"}");
                    return;
                }
            } catch (Throwable ignored) {
            }
            currentDocUri = null;
            currentDocName = "";
            prefs().edit().remove("lastDocUri").apply();
            nativeApi("POST", "/api/repath", "{\"oldPath\":\"" + jsonEscape(oldStr) + "\",\"newPath\":\"\"}");
        }
    }

    private String renameTreeItemJson(String targetPath, String newName) {
        String clean = newName == null ? "" : newName.trim();
        if (targetPath == null || targetPath.isEmpty() || clean.isEmpty() || clean.contains("/") || clean.contains("\\") || ".".equals(clean) || "..".equals(clean)) {
            return "{\"error\":\"名称或路径无效\"}";
        }
        try {
            Uri uri = Uri.parse(targetPath);
            if (!isKnownDocument(uri)) return "{\"error\":\"路径不在已授权的文件夹内\"}";
            Uri renamed = DocumentsContract.renameDocument(getContentResolver(), uri, clean);
            if (renamed == null) return "{\"error\":\"重命名失败\"}";
            String tree = treeRoot();
            Uri treeDoc = tree.isEmpty() ? null : Uri.parse(tree);
            updateActiveSafAfterRelocate(treeDoc, uri, renamed, clean);
            assetUriCache.clear();
            org.json.JSONObject out = new org.json.JSONObject();
            out.put("path", renamed.toString());
            return out.toString();
        } catch (Throwable t) {
            return "{\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
        }
    }

    /// Deleted SAF documents are copied here first: SAF has no recycle bin, and a
    /// plain deleteDocument() is unrecoverable. The path matches the desktop
    /// engine trash folder (DIANMO_HOME/trash), so /api/trash lists both.
    private File androidTrashDir() {
        File dir = new File(getFilesDir(), "dianmo/trash");
        if (!dir.exists()) dir.mkdirs();
        return dir;
    }

    /// Where the original SAF identity of each trashed file is kept, so restore
    /// can put it back (a sibling folder, so /api/trash does not list it).
    private File androidTrashMetaDir() {
        File dir = new File(getFilesDir(), "dianmo/trashmeta");
        if (!dir.exists()) dir.mkdirs();
        return dir;
    }

    private String safeFileName(String name) {
        String safe = (name == null || name.isEmpty()) ? "note.md" : name;
        return safe.replaceAll("[\\\\/:*?\"<>|]", "_");
    }

    /// Copy a SAF document into the app trash and record where it came from.
    private File trashCopyOf(Uri target, Uri parent) throws Exception {
        File trash = androidTrashDir();
        long stamp = System.currentTimeMillis() / 1000L;
        String name = safeFileName(displayNameOf(target));
        File copy = new File(trash, stamp + "-" + name);
        int n = 1;
        while (copy.exists()) {
            copy = new File(trash, stamp + "-" + n + "-" + name);
            n += 1;
        }
        try (java.io.InputStream in = getContentResolver().openInputStream(target);
             java.io.FileOutputStream out = new java.io.FileOutputStream(copy)) {
            if (in == null) throw new java.io.IOException("无法读取原文件");
            byte[] buf = new byte[8192];
            int read;
            while ((read = in.read(buf)) > 0) out.write(buf, 0, read);
        }
        try {
            org.json.JSONObject meta = new org.json.JSONObject();
            meta.put("name", displayNameOf(target));
            meta.put("parent", parent == null ? "" : parent.toString());
            meta.put("stamp", stamp);
            java.io.FileWriter writer = new java.io.FileWriter(new File(androidTrashMetaDir(), copy.getName() + ".json"));
            try {
                writer.write(meta.toString());
            } finally {
                writer.close();
            }
        } catch (Throwable ignored) {
        }
        return copy;
    }

    /// Put a trashed file back next to where it used to live. Returns null on
    /// success, or a message explaining why it could not be restored.
    private String restoreTrashedFile(File trashed) {
        return restoreTrashedFileWithDir(trashed, null);
    }

    private String restoreTrashedFileWithDir(File trashed, String[] outDir) {
        File metaFile = new File(androidTrashMetaDir(), trashed.getName() + ".json");
        if (!metaFile.exists()) return "这条记录没有原始位置（可能来自桌面端）";
        try {
            org.json.JSONObject meta = new org.json.JSONObject(readAllText(metaFile));
            String parentRaw = meta.optString("parent", "");
            if (parentRaw.isEmpty()) return "这条记录没有原始位置";
            Uri parent = Uri.parse(parentRaw);
            if (!isKnownDocument(parent)) return "原目录的授权已失效，请重新选择文件夹";
            String name = meta.optString("name", trashed.getName());
            if (name.isEmpty()) name = "note.md";
            String mime = imageMimeOf(name);
            if (mime == null) mime = isMarkdownName(name) ? "text/markdown" : "application/octet-stream";
            Uri created = DocumentsContract.createDocument(getContentResolver(), parent, mime, name);
            if (created == null) return "无法在原目录创建文件";
            byte[] data = readAllBytes(trashed);
            try (java.io.OutputStream out = getContentResolver().openOutputStream(created)) {
                if (out == null) return "无法写入恢复的文件";
                out.write(data);
            }
            trashed.delete();
            metaFile.delete();
            assetUriCache.clear();
            invalidateSearchCache(null);
            if (outDir != null && outDir.length > 0) outDir[0] = parentRaw;
            return null;
        } catch (Throwable t) {
            return "恢复失败：" + (t.getMessage() == null ? t.getClass().getSimpleName() : t.getMessage());
        }
    }

    private String readAllText(File file) throws java.io.IOException {
        return new String(readAllBytes(file), StandardCharsets.UTF_8);
    }

    private byte[] readAllBytes(File file) throws java.io.IOException {
        try (java.io.InputStream in = new java.io.FileInputStream(file)) {
            java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
            byte[] buf = new byte[8192];
            int n;
            while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
            return out.toByteArray();
        }
    }

    /// The folder URI that contains this document, or null at the tree root.
    private Uri parentOfDocument(Uri doc) {
        try {
            String tree = treeRoot();
            if (tree.isEmpty()) return null;
            Uri treeDoc = Uri.parse(tree);
            String id = DocumentsContract.getDocumentId(doc);
            int cut = id.lastIndexOf(47);
            String parentId = cut > 0 ? id.substring(0, cut) : DocumentsContract.getTreeDocumentId(treeDoc);
            return DocumentsContract.buildDocumentUriUsingTree(treeDoc, parentId);
        } catch (Throwable t) {
            return null;
        }
    }

    private String restoreTrashItemJson(String trashPath) {
        if (trashPath == null || trashPath.isEmpty()) return "{\"error\":\"路径无效\"}";
        File trashed = new File(trashPath);
        if (!trashed.exists()) return "{\"error\":\"回收站里没有这个文件\"}";
        String[] outDir = new String[1];
        String problem = restoreTrashedFileWithDir(trashed, outDir);
        if (problem != null) return "{\"error\":\"" + jsonEscape(problem) + "\"}";
        if (outDir[0] != null && !outDir[0].isEmpty()) {
            return "{\"ok\":true,\"dir\":\"" + jsonEscape(outDir[0]) + "\"}";
        }
        return "{\"ok\":true}";
    }

    private String deleteTreeItemJson(String targetPath) {
        if (targetPath == null || targetPath.isEmpty()) return "{\"error\":\"路径无效\"}";
        try {
            Uri target = Uri.parse(targetPath);
            if (!isKnownDocument(target)) return "{\"error\":\"路径不在已授权的文件夹内\"}";
            String mime = querySafMimeType(target);
            boolean isDir = DocumentsContract.Document.MIME_TYPE_DIR.equals(mime);
            File trashed = null;
            if (!isDir) {
                // SAF has no recycle bin: keep a copy first so a mis-tap is
                // recoverable, exactly like the desktop delete.
                try {
                    trashed = trashCopyOf(target, parentOfDocument(target));
                } catch (Throwable copyError) {
                    return "{\"error\":\"无法移入回收站：" + jsonEscape(String.valueOf(copyError.getMessage())) + "\"}";
                }
            }
            boolean ok;
            try {
                ok = DocumentsContract.deleteDocument(getContentResolver(), target);
            } catch (Throwable delError) {
                ok = false;
            }
            if (!ok) {
                if (trashed != null) {
                    trashed.delete();
                    new File(androidTrashMetaDir(), trashed.getName() + ".json").delete();
                }
                return "{\"error\":\"删除失败\"}";
            }
            assetUriCache.clear();
            if (currentDocUri != null && isSafDescendantOrSame(currentDocUri, target)) {
                String oldPath = currentDocUri.toString();
                currentDocUri = null;
                currentDocName = "";
                prefs().edit().remove("lastDocUri").apply();
                nativeApi("POST", "/api/repath", "{\"oldPath\":\"" + jsonEscape(oldPath) + "\",\"newPath\":\"\"}");
            }
            return "{\"ok\":true}";
        } catch (Throwable t) {
            return "{\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
        }
    }

    private void syncCurrentDocFromApiReply(String reply) {
        if (reply == null || reply.isEmpty()) return;
        try {
            org.json.JSONObject obj = new org.json.JSONObject(reply);
            org.json.JSONObject state = obj.optJSONObject("state");
            if (state == null) return;
            String p = state.optString("path", "").trim();
            if (p.startsWith("content://")) {
                currentDocUri = Uri.parse(p);
                currentDocName = displayNameOf(currentDocUri);
                prefs().edit().putString("lastDocUri", currentDocUri.toString()).apply();
            } else {
                currentDocUri = null;
                currentDocName = p.isEmpty() ? "" : new File(p).getName();
                prefs().edit().remove("lastDocUri").apply();
            }
        } catch (Throwable ignored) {
        }
    }

    public class ApiBridge {
        @JavascriptInterface
        public String api(String method, String path, String body) {
            try {
                org.json.JSONObject bodyJson = null;
                String docPath = "";
                if (body != null && !body.isEmpty()) {
                    try {
                        bodyJson = new org.json.JSONObject(body);
                        docPath = bodyJson.optString("path", "");
                    } catch (Exception ignored) {
                    }
                }
                if ("/api/open".equals(path) && docPath.startsWith("content://")) {
                    loadPicked(Uri.parse(docPath), false);
                    return nativeApi("GET", "/api/boot", "");
                }
                if ("/api/boot".equals(path) || "/api/view".equals(path)) {
                    // the engine has no filesystem path on Android; the SAF URI is
                    // the document identity the front end should show
                    org.json.JSONObject reply = new org.json.JSONObject(nativeApi(method, path, body == null ? "" : body));
                    if (currentDocUri != null && reply.optJSONObject("state") != null) {
                        // the SAF URI is the document identity the page needs; it
                        // derives the readable form from it
                        reply.getJSONObject("state").put("path", currentDocUri.toString());
                    }
                    // Keep the engine version when it has one; it is what the
                    // update check compares against. appVersion() only fills in
                    // the gap for a build whose engine omits it.
                    if (reply.optString("version", "").isEmpty()) {
                        reply.put("version", appVersion());
                    }
                    return reply.toString();
                }
                if ("/api/save".equals(path)) {
                    final Uri targetUri = currentDocUri;
                    org.json.JSONObject boot;
                    org.json.JSONObject marked;
                    String savedAs;
                    synchronized (docWriteLock) {
                        boot = new org.json.JSONObject(nativeApi("GET", "/api/boot", ""));
                        // A note in our own directory needs no SAF picker: we own
                        // the file. Only an untitled buffer or a path outside the
                        // app dir has to ask where to put it.
                        String enginePath = boot.optJSONObject("state") != null
                                ? boot.getJSONObject("state").optString("path", "") : "";
                        File ownFile = privateWritableFile(enginePath);
                        if (targetUri == null && ownFile == null) {
                            runOnUiThread(new Runnable() {
                                @Override public void run() { pickSaveAs(); }
                            });
                            return "{\"pending\":true}";
                        }
                        if (targetUri != null) {
                            writeUriText(targetUri, boot.optString("text", ""));
                        } else {
                            writeFileText(ownFile, boot.optString("text", ""));
                        }
                        // the engine's /api/save clears the crash-recovery draft and the
                        // dirty flag; this bridge branch bypasses it, so do both here
                        nativeApi("POST", "/api/draft/discard", "{}");
                        savedAs = targetUri != null ? targetUri.toString() : ownFile.getAbsolutePath();
                        marked = new org.json.JSONObject(nativeApi(
                                "POST", "/api/mark-saved", "{\"path\":\"" + jsonEscape(savedAs) + "\"}"));
                    }
                    if (marked.optJSONObject("state") != null) {
                        boot.put("state", marked.getJSONObject("state"));
                    }
                    org.json.JSONObject state = boot.optJSONObject("state");
                    if (state != null) state.put("path", savedAs);
                    boot.put("saved", currentDocName);
                    return boot.toString();
                }
                if (path.startsWith("/api/fs/list")) {
                    boolean includeImages = bodyJson != null && bodyJson.optBoolean("includeImages", false);
                    return listDirJson(docPath, includeImages);
                }
                if (path.startsWith("/api/fs/find")) {
                    return findJson(docPath);
                }
                if ("/api/search/all".equals(path)) {
                    String searchRoot = bodyJson != null ? bodyJson.optString("root", "") : "";
                    if (searchRoot.startsWith("content://") || !treeRoot().isEmpty()) {
                        return searchAllJson(bodyJson != null ? bodyJson : new org.json.JSONObject());
                    }
                }
                if ("/api/assets/refs".equals(path) && !treeRoot().isEmpty()) {
                    return findImageRefsSafJson(bodyJson != null ? bodyJson : new org.json.JSONObject());
                }
                if ("/api/assets/locate".equals(path) && !treeRoot().isEmpty()) {
                    return locateAssetSafJson(bodyJson != null ? bodyJson : new org.json.JSONObject());
                }
                if ("/api/assets/clean".equals(path) && !treeRoot().isEmpty()) {
                    return cleanAssetsSafJson(bodyJson != null ? bodyJson : new org.json.JSONObject());
                }
                if ("/api/image/save-dir".equals(path) && !treeRoot().isEmpty()) {
                    return resolveSafImageSaveDirJson(bodyJson != null ? bodyJson : new org.json.JSONObject());
                }
                if ("/api/image/save".equals(path) && !treeRoot().isEmpty()) {
                    return saveSafImageJson(bodyJson != null ? bodyJson : new org.json.JSONObject());
                }
                if ("/api/fs/create".equals(path) || "/api/fs/new".equals(path)) {
                    String dir = bodyJson != null ? bodyJson.optString("dir", "") : "";
                    String name = bodyJson != null ? bodyJson.optString("name", "") : "";
                    boolean isDir = bodyJson != null && "dir".equals(bodyJson.optString("kind", ""));
                    invalidateSearchCache(null);
                    return createTreeItemJson(dir, name, isDir);
                }
                if ("/api/fs/rename".equals(path)) {
                    String name = bodyJson != null ? bodyJson.optString("name", "") : "";
                    invalidateSearchCache(null);
                    if (docPath == null || !docPath.startsWith("content://")) {
                        return nativeApi(method, path, body == null ? "" : body);
                    }
                    return renameTreeItemJson(docPath, name);
                }
                if ("/api/fs/delete".equals(path)) {
                    invalidateSearchCache(null);
                    // a note in our own directory is a plain file: let the
                    // engine delete it (it has its own trash)
                    if (docPath == null || !docPath.startsWith("content://")) {
                        return nativeApi(method, path, body == null ? "" : body);
                    }
                    return deleteTreeItemJson(docPath);
                }
                if ("/api/trash/restore".equals(path)) {
                    String trashed = bodyJson != null ? bodyJson.optString("path", "") : "";
                    if (trashed.startsWith(getFilesDir().getAbsolutePath())) {
                        return restoreTrashItemJson(trashed);
                    }
                    return nativeApi(method, path, body == null ? "" : body);
                }
                if ("/api/trash/empty".equals(path)) {
                    String emptied = nativeApi(method, path, body == null ? "" : body);
                    // the sidecars describe files that no longer exist
                    try {
                        File[] metas = androidTrashMetaDir().listFiles();
                        if (metas != null) for (File f : metas) f.delete();
                    } catch (Throwable ignored) {
                    }
                    return emptied;
                }
                if ("/api/fs/move".equals(path)) {
                    String dir = bodyJson != null ? bodyJson.optString("dir", "") : "";
                    invalidateSearchCache(null);
                    return moveTreeItemJson(docPath, dir);
                }
                if ("/api/open".equals(path)
                        || "/api/new".equals(path)
                        || "/api/fs/wikilink".equals(path)
                        || path.startsWith("/api/tab/select")
                        || path.startsWith("/api/tab/new")
                        || path.startsWith("/api/tab/close")) {
                    String res = nativeApi(method, path, body == null ? "" : body);
                    syncCurrentDocFromApiReply(res);
                    return res;
                }
                return nativeApi(method, path, body == null ? "" : body);
            } catch (Throwable t) {
                return "{\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
            }
        }

        @JavascriptInterface
        public void searchAllAsync(final int reqId, final String bodyStr) {
            latestSearchReqId.set(reqId);
            searchExecutor.execute(new Runnable() {
                @Override
                public void run() {
                    if (latestSearchReqId.get() != reqId || !alive()) return;
                    String res;
                    try {
                        org.json.JSONObject b = (bodyStr != null && !bodyStr.isEmpty())
                                ? new org.json.JSONObject(bodyStr)
                                : new org.json.JSONObject();
                        String searchRoot = b.optString("root", "");
                        if (searchRoot.startsWith("content://") || !treeRoot().isEmpty()) {
                            res = searchAllJson(b, reqId);
                        } else {
                            res = nativeApi("POST", "/api/search/all", bodyStr == null ? "{}" : bodyStr);
                        }
                    } catch (Throwable t) {
                        res = "{\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
                    }
                    if (latestSearchReqId.get() != reqId || !alive()) return;
                    final String finalRes = res;
                    runOnUiThread(new Runnable() {
                        @Override
                        public void run() {
                            if (webView != null && alive() && latestSearchReqId.get() == reqId) {
                                webView.evaluateJavascript(
                                        "window.__mdrsSearchAllResult && window.__mdrsSearchAllResult("
                                                + reqId + "," + org.json.JSONObject.quote(finalRes) + ")",
                                        null);
                            }
                        }
                    });
                }
            });
        }

        @JavascriptInterface
        public void pickFile() {
            runOnUiThread(new Runnable() {
                @Override public void run() { pickNote(); }
            });
        }

        @JavascriptInterface
        public boolean systemDark() {
            int mode = getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
            return mode == Configuration.UI_MODE_NIGHT_YES;
        }

        @JavascriptInterface
        public void installUpdateUrls(final String jsonUrls, final String name, final String sha256) {
            final String[] urls;
            try {
                org.json.JSONArray arr = new org.json.JSONArray(jsonUrls);
                urls = new String[arr.length()];
                for (int i = 0; i < arr.length(); i++) urls[i] = arr.optString(i, "");
            } catch (Throwable t) {
                updateFailed("更新地址无效");
                return;
            }
            String ver = "";
            if (name != null) {
                ver = name.replaceFirst("^dianmo-", "").replaceFirst("\\.apk$", "");
            }
            startBackgroundUpdateDownload(urls, name, ver, sha256);
        }

        @JavascriptInterface
        public void installUpdate(final String url, final String name) {
            if (!isAllowedUpdateUrl(url) || !isGithubOwnedHost(hostOf(url))) {
                updateFailed("更新地址无效或缺少校验值");
                return;
            }
            startBackgroundUpdateDownload(new String[]{url}, name, "", "");
        }

        @JavascriptInterface
        public void cancelUpdateDownload() {
            Intent svc = new Intent(MainActivity.this, UpdateDownloadService.class);
            svc.setAction(UpdateDownloadService.ACTION_CANCEL);
            try {
                startService(svc);
            } catch (Throwable ignored) {
            }
        }

        @JavascriptInterface
        public String updateDownloadState() {
            return UpdateDownloadService.stateJson();
        }

        @JavascriptInterface
        public void openExternal(final String url) {
            launchExternal(url);
        }

        @JavascriptInterface
        public void exportPdf() {
            exportPdf("{}");
        }

        @JavascriptInterface
        public void exportPdf(final String optsJson) {
            final String payload = (optsJson == null || optsJson.isEmpty()) ? "{}" : optsJson;
            new Thread(new Runnable() {
                @Override public void run() {
                    renderDirectPdf(payload);
                }
            }, "mdrs-pdf-prep").start();
        }

        @JavascriptInterface
        public void exportPng(final String optsJson) {
            final String payload = (optsJson == null || optsJson.isEmpty()) ? "{}" : optsJson;
            new Thread(new Runnable() {
                @Override public void run() {
                    renderDirectPng(payload);
                }
            }, "mdrs-png-prep").start();
        }

        @JavascriptInterface
        public void exportDocx(final String optsJson) {
            final String payload = (optsJson == null || optsJson.isEmpty()) ? "{}" : optsJson;
            new Thread(new Runnable() {
                @Override public void run() {
                    renderDirectDocx(payload);
                }
            }, "mdrs-docx-prep").start();
        }

        @JavascriptInterface
        public void exportText(final String text, final String name) {
            runOnUiThread(new Runnable() {
                @Override public void run() {
                    pendingExportText = text;
                    Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
                    intent.addCategory(Intent.CATEGORY_OPENABLE);
                    intent.setType("text/html");
                    intent.putExtra(Intent.EXTRA_TITLE, name == null || name.isEmpty() ? "export.html" : name);
                    try {
                        startActivityForResult(intent, REQ_EXPORT);
                    } catch (Throwable t) {
                        pendingExportText = null;
                        Toast.makeText(MainActivity.this, "无法打开保存界面", Toast.LENGTH_SHORT).show();
                    }
                }
            });
        }

        @JavascriptInterface
        public void checkUpdate() {
            checkUpdateInBackground(true);
        }

        @JavascriptInterface
        public void setAutoUpdate(final boolean enabled) {
            prefs().edit().putBoolean("autoUpdateCheck", enabled).apply();
        }

        @JavascriptInterface
        public boolean getAutoUpdate() {
            return prefs().getBoolean("autoUpdateCheck", true);
        }

        @JavascriptInterface
        public void setTheme(final boolean dark, final String statusBg) {
            runOnUiThread(new Runnable() {
                @Override public void run() { applySystemBars(dark, statusBg, null); }
            });
        }

        @JavascriptInterface
        public void setThemePalette(final boolean dark, final String statusBg, final String pageBg) {
            runOnUiThread(new Runnable() {
                @Override public void run() { applySystemBars(dark, statusBg, pageBg); }
            });
        }

        @JavascriptInterface
        public void pickFolder() {
            // must be qualified: the bridge has its own pickFolder(), so an
            // unqualified call recursed into itself and blew the stack
            runOnUiThread(new Runnable() {
                @Override public void run() { MainActivity.this.pickFolder(); }
            });
        }

        @JavascriptInterface
        public String treeRoot() {
            return MainActivity.this.treeRoot();
        }

        /// Ancestor directories of the open document inside the picked tree.
        @JavascriptInterface
        public String pathChain(String filePath) {
            return MainActivity.this.pathChainJson(filePath);
        }
    }

    /// Explain a missing native library instead of crashing on the first call.
    private void showUnsupportedAbi() {
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(24), dp(64), dp(24), dp(24));
        box.setBackgroundColor(0xFF15171C);
        TextView title = new TextView(this);
        title.setText("无法启动点墨");
        title.setTextSize(20);
        title.setTextColor(0xFFF2F4F8);
        TextView body = new TextView(this);
        body.setText("当前设备缺少这个版本的原生库（安装包支持 arm64-v8a / armeabi-v7a / x86_64 / x86）。\n\n"
                + "请确认安装的是完整安装包，而不是只含单一架构的版本。");
        body.setTextSize(15);
        body.setTextColor(0xFFB9C0CC);
        body.setPadding(0, dp(12), 0, 0);
        box.addView(title);
        box.addView(body);
        setContentView(box);
    }

    private boolean buildWebUi() {
        try {
            String html = readAsset("web/index.html");
            if (html == null) return false;
            webView = new WebView(this);
            WebSettings s = webView.getSettings();
            s.setJavaScriptEnabled(true);
            s.setDomStorageEnabled(true);
            s.setAllowFileAccess(false);
            // the page is a bundled asset; it never needs file:/content: access,
            // nor cross-origin reads from file URLs, nor mixed content
            s.setAllowFileAccessFromFileURLs(false);
            s.setAllowUniversalAccessFromFileURLs(false);
            s.setAllowContentAccess(false);
            s.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
            s.setSupportZoom(false);
            s.setBuiltInZoomControls(false);
            s.setDisplayZoomControls(false);
            s.setTextZoom(100);
            webView.setBackgroundColor(bgPrimary);
            // allows adb-driven verification (chrome://inspect); harmless in a
            // non-debuggable build because the flag only opens a local socket
            if ((getApplicationInfo().flags & android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0) {
                WebView.setWebContentsDebuggingEnabled(true);
            }
            webView.addJavascriptInterface(new ApiBridge(), "mdrs");
            // A WebView has no built-in dialogs: without this, prompt() returns
            // null and confirm() is always false, so "新建 / 重命名 / 删除" in the
            // file panel did nothing at all on the phone.
            // A WebView has no built-in dialogs: without this, prompt() returns
            // null and confirm() is always false, so "新建 / 重命名 / 删除" in the
            // file panel did nothing at all on the phone. These are styled to match
            // the app (rounded card, accent buttons) instead of the raw framework look.
            webView.setWebChromeClient(new WebChromeClient() {
                @Override
                public boolean onJsAlert(WebView view, String url, String message, final android.webkit.JsResult result) {
                    if (!alive()) { result.cancel(); return true; }
                    AlertDialog dialog = new AlertDialog.Builder(MainActivity.this)
                            .setView(dialogBody(null, dialogText(message)))
                            .setPositiveButton("好", new DialogInterface.OnClickListener() {
                                @Override public void onClick(DialogInterface d, int w) { result.confirm(); }
                            })
                            .setOnCancelListener(new DialogInterface.OnCancelListener() {
                                @Override public void onCancel(DialogInterface d) { result.cancel(); }
                            })
                            .create();
                    showStyledDialog(dialog, null);
                    return true;
                }

                @Override
                public boolean onJsConfirm(WebView view, String url, String message, final android.webkit.JsResult result) {
                    if (!alive()) { result.cancel(); return true; }
                    AlertDialog dialog = new AlertDialog.Builder(MainActivity.this)
                            .setView(dialogBody(null, dialogText(message)))
                            .setPositiveButton("确定", new DialogInterface.OnClickListener() {
                                @Override public void onClick(DialogInterface d, int w) { result.confirm(); }
                            })
                            .setNegativeButton("取消", new DialogInterface.OnClickListener() {
                                @Override public void onClick(DialogInterface d, int w) { result.cancel(); }
                            })
                            .setOnCancelListener(new DialogInterface.OnCancelListener() {
                                @Override public void onCancel(DialogInterface d) { result.cancel(); }
                            })
                            .create();
                    showStyledDialog(dialog, null);
                    return true;
                }

                @Override
                public boolean onJsPrompt(WebView view, String url, String message, String defaultValue,
                                          final android.webkit.JsPromptResult result) {
                    if (!alive()) { result.cancel(); return true; }
                    final EditText input = dialogInput(defaultValue);
                    AlertDialog dialog = new AlertDialog.Builder(MainActivity.this)
                            .setView(dialogBody(message, input))
                            .setPositiveButton("确定", new DialogInterface.OnClickListener() {
                                @Override public void onClick(DialogInterface d, int w) {
                                    result.confirm(input.getText().toString());
                                }
                            })
                            .setNegativeButton("取消", new DialogInterface.OnClickListener() {
                                @Override public void onClick(DialogInterface d, int w) { result.cancel(); }
                            })
                            .setOnCancelListener(new DialogInterface.OnCancelListener() {
                                @Override public void onCancel(DialogInterface d) { result.cancel(); }
                            })
                            .create();
                    showStyledDialog(dialog, input);
                    return true;
                }
            });
            webView.setWebViewClient(new WebViewClient() {
                @Override
                public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                    // safety net: anything the page did not hand over itself
                    String url = request.getUrl() == null ? "" : request.getUrl().toString();
                    if (url.startsWith("https://mdrs.local/")) return false;
                    if (url.startsWith("http://") || url.startsWith("https://")) {
                        launchExternal(url);
                    }
                    return true;
                }

                @Override
                public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
                    return interceptLocalAsset(request);
                }

                @Override
                public void onPageFinished(WebView view, String url) {
                    webReady = true;
                    flushPendingIntent();
                }

                @Override
                public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
                    if (request.isForMainFrame()) fallbackToNative("页面加载失败");
                }
            });
            webView.loadDataWithBaseURL("https://mdrs.local/", html, "text/html", "utf-8", null);
            webHost = new FrameLayout(this);
            webHost.addView(webView, new FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
            setContentView(webHost);
            return true;
        } catch (Throwable t) {
            return false;
        }
    }

    private void fallbackToNative(String why) {
        final WebView dead = webView;
        webView = null;
        webReady = false;
        destroyWebView(dead);
        Toast.makeText(this, "已切回原生视图：" + why, Toast.LENGTH_LONG).show();
        buildNativeUi();
        refreshDocument(false);
    }

    /// Tear a WebView down properly: dropping the reference alone keeps the page,
    //  its JS bridge and the Activity reachable from the WebView thread.
    private void destroyWebView(WebView view) {
        if (view == null) return;
        try {
            android.view.ViewParent parent = view.getParent();
            if (parent instanceof ViewGroup) {
                ((ViewGroup) parent).removeView(view);
            }
            view.removeJavascriptInterface("mdrs");
            view.setWebViewClient(null);
            view.loadUrl("about:blank");
            view.destroy();
        } catch (Throwable ignored) {
        }
    }

    @Override
    protected void onDestroy() {
        searchExecutor.shutdownNow();
        UpdateDownloadService.setListener(null);
        WebView export = activeExportWebView;
        activeExportWebView = null;
        cleanupExportView(export);
        WebView view = webView;
        webView = null;
        webReady = false;
        destroyWebView(view);
        super.onDestroy();
    }

    @Override
    protected void onResume() {
        super.onResume();
        activityResumed = true;
        if (pendingInstallFile != null && canInstallPackages()) {
            java.io.File apk = pendingInstallFile;
            pendingInstallFile = null;
            openInstaller(apk);
        }
    }

    @Override
    protected void onPause() {
        activityResumed = false;
        super.onPause();
        if (sourceMode && rawSourceEditor != null) {
            String t = rawSourceEditor.getText().toString();
            if (!t.equals(currentText)) {
                currentText = t;
                saveCurrentNote();
            }
        }
        // Autosave debounces 1.8 s and a backgrounded WebView can be killed
        // without another JS turn, so write once here while we still can.
        if (webView != null) {
            try {
                flushNow();
            } catch (Throwable t) {
                android.util.Log.w("mdrs", "flush on pause: " + t);
            }
        }
    }

    /// Write the engine text to wherever this document lives, and tell the
    //  engine it is safe. Used when the app leaves the foreground.
    private void flushNow() throws java.io.IOException {
        if (!libLoaded) return;
        synchronized (docWriteLock) {
            String text;
            String enginePath = "";
            try {
                org.json.JSONObject boot = new org.json.JSONObject(nativeApi("GET", "/api/boot", ""));
                org.json.JSONObject state = boot.optJSONObject("state");
                if (state != null && !state.optBoolean("dirty", false)) return;
                if (state != null) enginePath = state.optString("path", "");
                text = boot.optString("text", "");
            } catch (Throwable t) {
                return;
            }
            Uri target = currentDocUri;
            if (target != null) {
                try {
                    writeUriText(target, text);
                } catch (Throwable writeErr) {
                    nativeApi("POST", "/api/draft/save", "{}");
                    if (writeErr instanceof java.io.IOException) {
                        throw (java.io.IOException) writeErr;
                    }
                    throw new java.io.IOException(writeErr);
                }
            } else {
                File ownFile = privateWritableFile(enginePath);
                if (ownFile == null || !writeFileText(ownFile, text)) {
                    nativeApi("POST", "/api/draft/save", "{}");
                    return;
                }
            }
            nativeApi("POST", "/api/mark-saved", "{}");
            nativeApi("POST", "/api/draft/discard", "{}");
        }
    }

    private File getNotesDir() {
        File dir = new File(getFilesDir(), "notes");
        if (!dir.exists()) dir.mkdirs();
        return dir;
    }

    private boolean lastImeVisible = false;

    private void attachImeInsetListener(final View rootView) {
        if (rootView == null) return;
        if (android.os.Build.VERSION.SDK_INT >= 30) {
            rootView.setOnApplyWindowInsetsListener(new View.OnApplyWindowInsetsListener() {
                @Override
                public android.view.WindowInsets onApplyWindowInsets(View v, android.view.WindowInsets insets) {
                    boolean ime = insets.isVisible(android.view.WindowInsets.Type.ime());
                    if (ime != lastImeVisible) {
                        lastImeVisible = ime;
                        if (webView != null && alive()) {
                            webView.evaluateJavascript("window.__mdrsImeVisibility && window.__mdrsImeVisibility(" + ime + ")", null);
                        }
                    }
                    return v.onApplyWindowInsets(insets);
                }
            });
        } else {
            rootView.getViewTreeObserver().addOnGlobalLayoutListener(new android.view.ViewTreeObserver.OnGlobalLayoutListener() {
                @Override
                public void onGlobalLayout() {
                    if (!alive() || webView == null) return;
                    android.graphics.Rect r = new android.graphics.Rect();
                    rootView.getWindowVisibleDisplayFrame(r);
                    int screenH = rootView.getRootView().getHeight();
                    int keypadH = screenH - r.bottom;
                    boolean ime = keypadH > screenH * 0.16;
                    if (ime != lastImeVisible) {
                        lastImeVisible = ime;
                        webView.evaluateJavascript("window.__mdrsImeVisibility && window.__mdrsImeVisibility(" + ime + ")", null);
                    }
                }
            });
        }
    }

    private void applyThemeColors() {
        applyThemeColors(null, null);
    }

    private void applyThemeColors(String statusBgHex, String pageBgHex) {
        updateNativePalette(darkMode, statusBgHex, pageBgHex);
        applySystemBars(darkMode, statusBgHex, pageBgHex);
    }

    private void updateNativePalette(boolean dark, String statusBgHex, String pageBgHex) {
        darkMode = dark;
        if (dark) {
            bgPrimary = Color.parseColor("#1B1916");
            bgSecondary = Color.parseColor("#232019");
            bgCode = Color.parseColor("#21252E");
            fgPrimary = Color.parseColor("#E9E4DA");
            fgMuted = Color.parseColor("#A69C8B");
            borderCol = Color.parseColor("#332E27");
            accentCol = Color.parseColor("#6EA8FF");
            markBgCol = Color.parseColor("#5A4B1C");
        } else {
            bgPrimary = Color.parseColor("#FAF8F3");
            bgSecondary = Color.parseColor("#F3EFE6");
            bgCode = Color.parseColor("#F2EEE4");
            fgPrimary = Color.parseColor("#2B2722");
            fgMuted = Color.parseColor("#6E6759");
            borderCol = Color.parseColor("#E5DFD2");
            accentCol = Color.parseColor("#2F6FEB");
            markBgCol = Color.parseColor("#FFF2B2");
        }
        if (pageBgHex != null && pageBgHex.startsWith("#")) {
            try { bgPrimary = Color.parseColor(pageBgHex); } catch (Throwable ignored) {}
        }
        if (statusBgHex != null && statusBgHex.startsWith("#")) {
            try { bgSecondary = Color.parseColor(statusBgHex); } catch (Throwable ignored) {}
        }
    }

    private void applySystemBars(boolean dark, String statusBg) {
        applySystemBars(dark, statusBg, null);
    }

    /// Paint the system bars and native chrome from the *page* theme.
    private void applySystemBars(boolean dark, String statusBg, String pageBgStr) {
        updateNativePalette(dark, statusBg, pageBgStr);
        int status = bgSecondary;
        int pageBg = bgPrimary;
        try {
            android.content.SharedPreferences.Editor ed = prefs().edit().putBoolean("lastThemeDark", dark);
            if (statusBg != null && statusBg.startsWith("#")) ed.putString("lastStatusBg", statusBg);
            if (pageBgStr != null && pageBgStr.startsWith("#")) ed.putString("lastPageBg", pageBgStr);
            ed.apply();
        } catch (Throwable ignored) {
        }
        if (android.os.Build.VERSION.SDK_INT >= 21) {
            try {
                getWindow().setStatusBarColor(status);
                getWindow().setNavigationBarColor(pageBg);
                getWindow().setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(pageBg));
                final View decor = getWindow().getDecorView();
                if (decor != null) {
                    boolean appliedWithController = false;
                    if (android.os.Build.VERSION.SDK_INT >= 30) {
                        android.view.WindowInsetsController ctrl = decor.getWindowInsetsController();
                        if (ctrl != null) {
                            int mask = android.view.WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                                    | android.view.WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                            ctrl.setSystemBarsAppearance(dark ? 0 : mask, mask);
                            appliedWithController = true;
                        } else {
                            final boolean wantDark = dark;
                            decor.post(new Runnable() {
                                @Override public void run() {
                                    if (!alive()) return;
                                    try {
                                        android.view.WindowInsetsController c = decor.getWindowInsetsController();
                                        if (c != null) {
                                            int mask = android.view.WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS
                                                    | android.view.WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                                            c.setSystemBarsAppearance(wantDark ? 0 : mask, mask);
                                        }
                                    } catch (Throwable ignored) {
                                    }
                                }
                            });
                        }
                    }
                    if (!appliedWithController) {
                        int flags = decor.getSystemUiVisibility();
                        if (android.os.Build.VERSION.SDK_INT >= 23) {
                            flags = dark
                                    ? (flags & ~View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR)
                                    : (flags | View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR);
                        }
                        if (android.os.Build.VERSION.SDK_INT >= 26) {
                            flags = dark
                                    ? (flags & ~View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR)
                                    : (flags | View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR);
                        }
                        decor.setSystemUiVisibility(flags);
                    }
                }
            } catch (Throwable ignored) {
            }
        }
        if (webView != null) webView.setBackgroundColor(pageBg);
    }

    // ----- styled JS dialogs (prompt / confirm / alert) -----

    /// A rounded, bordered box; radius in dp. Same palette as the native UI.
    private GradientDrawable roundedBox(int fill, int stroke, float radius) {
        GradientDrawable box = new GradientDrawable();
        box.setColor(fill);
        box.setCornerRadius(dp(radius));
        if (stroke != 0) box.setStroke(dp(1), stroke);
        return box;
    }

    /// Title above an optional input/body, with the padding the card needs.
    private LinearLayout dialogBody(String title, View content) {
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(22), dp(18), dp(22), dp(6));
        if (title != null && !title.isEmpty()) {
            TextView t = new TextView(this);
            t.setText(title);
            t.setTextSize(16);
            t.setTypeface(Typeface.DEFAULT_BOLD);
            t.setTextColor(fgPrimary);
            box.addView(t);
        }
        if (content != null) {
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            lp.topMargin = dp(14);
            box.addView(content, lp);
        }
        return box;
    }

    private TextView dialogText(String text) {
        TextView t = new TextView(this);
        t.setText(text);
        t.setTextSize(14.5f);
        t.setTextColor(fgPrimary);
        t.setLineSpacing(dp(3), 1f);
        return t;
    }

    /// A single-line field with its own rounded background instead of the
    /// framework underline, pre-selected so the suggested name is replaced
    /// by whatever the user starts typing.
    private EditText dialogInput(String value) {
        EditText input = new EditText(this);
        input.setText(value == null ? "" : value);
        input.setSingleLine(true);
        input.setTextSize(15);
        input.setTextColor(fgPrimary);
        input.setHintTextColor(fgMuted);
        input.setPadding(dp(12), dp(10), dp(12), dp(10));
        input.setBackground(roundedBox(bgPrimary, borderCol, 10));
        try {
            input.selectAll();
        } catch (Throwable ignored) {
        }
        return input;
    }

    /// Show the dialog, then apply the card look: rounded window, dim backdrop,
    /// accent confirm and muted cancel.
    private void showStyledDialog(final AlertDialog dialog, final EditText focusTarget) {
        dialog.setOnShowListener(new DialogInterface.OnShowListener() {
            @Override public void onShow(DialogInterface d) {
                try {
                    android.view.Window w = dialog.getWindow();
                    if (w != null) {
                        // The window background also carries the dialog margins,
                        // so the card is inset instead of replacing them (a bare
                        // shape would stretch the dialog to the screen edges).
                        android.graphics.drawable.InsetDrawable card =
                                new android.graphics.drawable.InsetDrawable(
                                        roundedBox(bgSecondary, borderCol, 18),
                                        dp(20), dp(24), dp(20), dp(24));
                        w.setBackgroundDrawable(card);
                        w.setDimAmount(0.5f);
                    }
                    if (dialog.getButton(AlertDialog.BUTTON_POSITIVE) != null)
                        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setTextColor(accentCol);
                    if (dialog.getButton(AlertDialog.BUTTON_NEGATIVE) != null)
                        dialog.getButton(AlertDialog.BUTTON_NEGATIVE).setTextColor(fgMuted);
                    if (dialog.getButton(AlertDialog.BUTTON_NEUTRAL) != null)
                        dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setTextColor(fgMuted);
                } catch (Throwable ignored) {
                }
                if (focusTarget != null) {
                    focusTarget.requestFocus();
                    try {
                        focusTarget.setSelection(0, focusTarget.getText().length());
                    } catch (Throwable ignored) {
                    }
                    try {
                        android.view.Window w = dialog.getWindow();
                        if (w != null) {
                            w.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
                        }
                    } catch (Throwable ignored) {
                    }
                }
            }
        });
        dialog.show();
    }

    private int dp(float v) {
        return Math.round(TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics()));
    }

    private GradientDrawable roundRect(int fill, int stroke, float radiusDp) {
        GradientDrawable gd = new GradientDrawable();
        gd.setColor(fill);
        gd.setCornerRadius(dp(radiusDp));
        if (stroke != 0) gd.setStroke(dp(1), stroke);
        return gd;
    }

    private void buildNativeUi() {
        rootLayout = new LinearLayout(this);
        rootLayout.setOrientation(LinearLayout.VERTICAL);
        rootLayout.setBackgroundColor(bgPrimary);
        rootLayout.setLayoutParams(new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        // 1. Clean Native Top App Bar: [☰ 笔记/大纲]   Title   [↶] [↷] [⋯]
        topBar = new LinearLayout(this);
        topBar.setOrientation(LinearLayout.HORIZONTAL);
        topBar.setGravity(Gravity.CENTER_VERTICAL);
        topBar.setBackgroundColor(bgSecondary);
        topBar.setPadding(dp(12), dp(10), dp(12), dp(10));

        TextView menuBtn = makeIconBtn("☰", new View.OnClickListener() {
            @Override
            public void onClick(View v) { showNavSheet(); }
        });
        topBar.addView(menuBtn);

        titleLabel = new TextView(this);
        titleLabel.setText(currentFileName.replace(".md", ""));
        titleLabel.setTextColor(fgPrimary);
        titleLabel.setTextSize(TypedValue.COMPLEX_UNIT_SP, 17);
        titleLabel.setTypeface(Typeface.DEFAULT_BOLD);
        titleLabel.setSingleLine(true);
        titleLabel.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) { showFilesDialog(); }
        });
        LinearLayout.LayoutParams titleLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        titleLp.leftMargin = dp(12);
        titleLp.rightMargin = dp(8);
        topBar.addView(titleLabel, titleLp);

        TextView undoBtn = makeIconBtn("↶", new View.OnClickListener() {
            @Override
            public void onClick(View v) { performUndo(); }
        });
        topBar.addView(undoBtn);

        TextView redoBtn = makeIconBtn("↷", new View.OnClickListener() {
            @Override
            public void onClick(View v) { performRedo(); }
        });
        LinearLayout.LayoutParams rdLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        rdLp.leftMargin = dp(6);
        topBar.addView(redoBtn, rdLp);

        themeBtn = makeIconBtn("⋯", new View.OnClickListener() {
            @Override
            public void onClick(View v) { showMoreMenu(); }
        });
        LinearLayout.LayoutParams thLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        thLp.leftMargin = dp(6);
        topBar.addView(themeBtn, thLp);

        rootLayout.addView(topBar, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        View topDivider = new View(this);
        topDivider.setBackgroundColor(borderCol);
        rootLayout.addView(topDivider, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(1)));

        // 2. Main Document Area (Native Block ScrollView + Source EditText)
        FrameLayout centerFrame = new FrameLayout(this);
        docScroller = new ScrollView(this);
        docScroller.setFillViewport(true);

        blockContainer = new LinearLayout(this);
        blockContainer.setOrientation(LinearLayout.VERTICAL);
        blockContainer.setPadding(dp(18), dp(16), dp(18), dp(80));
        docScroller.addView(blockContainer, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        rawSourceEditor = new EditText(this);
        rawSourceEditor.setVisibility(View.GONE);
        rawSourceEditor.setGravity(Gravity.TOP | Gravity.START);
        rawSourceEditor.setBackgroundColor(bgPrimary);
        rawSourceEditor.setTextColor(fgPrimary);
        rawSourceEditor.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        rawSourceEditor.setTypeface(Typeface.MONOSPACE);
        rawSourceEditor.setPadding(dp(16), dp(16), dp(16), dp(80));
        rawSourceEditor.setLineSpacing(dp(4), 1.15f);

        centerFrame.addView(docScroller, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
        centerFrame.addView(rawSourceEditor, new FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        rootLayout.addView(centerFrame, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f));

        // 3. Native Quick Markdown Formatting Toolbar (above keyboard)
        View fmtDivider = new View(this);
        fmtDivider.setBackgroundColor(borderCol);
        rootLayout.addView(fmtDivider, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(1)));

        formatScroll = new HorizontalScrollView(this);
        formatScroll.setHorizontalScrollBarEnabled(false);
        formatScroll.setBackgroundColor(bgSecondary);
        LinearLayout fmtRow = new LinearLayout(this);
        fmtRow.setOrientation(LinearLayout.HORIZONTAL);
        fmtRow.setPadding(dp(10), dp(6), dp(10), dp(6));

        String[][] quickOps = new String[][]{
                {"+ 段落", "ADD_P"},
                {"H1", "H1"},
                {"H2", "H2"},
                {"H3", "H3"},
                {"粗体", "BOLD"},
                {"斜体", "ITALIC"},
                {"高亮", "MARK"},
                {"任务 [ ]", "TASK"},
                {"列表 •", "BULLET"},
                {"引用 >", "QUOTE"},
                {"提示框", "CALLOUT"},
                {"代码块", "CODE"},
                {"3×3 表格", "TABLE"},
                {"分隔线", "HR"}
        };
        for (int i = 0; i < quickOps.length; i++) {
            final String code = quickOps[i][1];
            TextView chip = makeActionChip(quickOps[i][0], new View.OnClickListener() {
                @Override
                public void onClick(View v) { applyQuickInsert(code); }
            });
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
            if (i > 0) lp.leftMargin = dp(6);
            fmtRow.addView(chip, lp);
        }
        formatScroll.addView(fmtRow);
        rootLayout.addView(formatScroll, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        // 4. Native Bottom Status Bar
        View botDivider = new View(this);
        botDivider.setBackgroundColor(borderCol);
        rootLayout.addView(botDivider, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(1)));

        statusBar = new LinearLayout(this);
        statusBar.setOrientation(LinearLayout.HORIZONTAL);
        statusBar.setGravity(Gravity.CENTER_VERTICAL);
        statusBar.setBackgroundColor(bgSecondary);
        statusBar.setPadding(dp(12), dp(8), dp(12), dp(8));

        modeBtn = makeActionChip(sourceMode ? "即时渲染" : "</> 源码", new View.OnClickListener() {
            @Override
            public void onClick(View v) { toggleSourceMode(); }
        });
        statusBar.addView(modeBtn);

        statsLabel = new TextView(this);
        statsLabel.setTextColor(fgMuted);
        statsLabel.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        statsLabel.setGravity(Gravity.END);
        LinearLayout.LayoutParams stLp = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f);
        statusBar.addView(statsLabel, stLp);

        rootLayout.addView(statusBar, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        setContentView(rootLayout);
    }

    private TextView makeActionChip(String label, View.OnClickListener listener) {
        TextView tv = new TextView(this);
        tv.setText(label);
        tv.setTextColor(fgPrimary);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13.5f);
        tv.setGravity(Gravity.CENTER);
        tv.setMinHeight(dp(40));
        tv.setPadding(dp(15), dp(9), dp(15), dp(9));
        tv.setBackground(roundRect(bgCode, borderCol, 10));
        tv.setOnClickListener(listener);
        return tv;
    }

    private TextView makeIconBtn(String icon, View.OnClickListener listener) {
        TextView tv = new TextView(this);
        tv.setText(icon);
        tv.setTextColor(fgPrimary);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 18);
        tv.setGravity(Gravity.CENTER);
        // 44dp is the smallest comfortable touch target (Material: 48dp).
        tv.setMinWidth(dp(44));
        tv.setMinHeight(dp(44));
        tv.setPadding(dp(10), dp(6), dp(10), dp(6));
        tv.setBackground(roundRect(bgCode, borderCol, 8));
        tv.setOnClickListener(listener);
        return tv;
    }

    private void showNavSheet() {
        String[] opts = new String[]{
                "📁  本地笔记库（打开 / 新建）",
                "📑  文档大纲跳转",
                "➕  新建一篇 Markdown 笔记"
        };
        new AlertDialog.Builder(this)
                .setTitle("导航")
                .setItems(opts, new DialogInterface.OnClickListener() {
                    @Override
                    public void onClick(DialogInterface dialog, int which) {
                        if (which == 0) showFilesDialog();
                        else if (which == 1) showOutlineDialog();
                        else if (which == 2) promptCreateNote();
                    }
                })
                .show();
    }

    private void showMoreMenu() {
        String[] opts = new String[]{
                sourceMode ? "👁  切换为「即时渲染」视图" : "📝  切换为「Markdown 源码」视图",
                darkMode ? "☀  切换为「亮色主题」" : "🌙  切换为「暗色主题」",
                "📋  复制全文 Markdown 到剪贴板"
        };
        new AlertDialog.Builder(this)
                .setTitle("更多操作")
                .setItems(opts, new DialogInterface.OnClickListener() {
                    @Override
                    public void onClick(DialogInterface dialog, int which) {
                        if (which == 0) {
                            toggleSourceMode();
                        } else if (which == 1) {
                            darkMode = !darkMode;
                            applyThemeColors();
                            buildNativeUi();
                            refreshDocument(false);
                        } else if (which == 2) {
                            ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                            if (cm != null) {
                                cm.setPrimaryClip(ClipData.newPlainText("markdown", currentText));
                                Toast.makeText(MainActivity.this, "全文已复制", Toast.LENGTH_SHORT).show();
                            }
                        }
                    }
                })
                .show();
    }

    private void commitNewText(String nextText, boolean recordHistory) {
        if (nextText.equals(currentText)) return;
        if (recordHistory) {
            undoStack.add(currentText);
            if (undoStack.size() > 100) undoStack.remove(0);
            redoStack.clear();
        }
        currentText = nextText;
        saveCurrentNote();
        refreshDocument(false);
    }

    private void performUndo() {
        if (sourceMode) {
            currentText = rawSourceEditor.getText().toString();
        }
        if (undoStack.isEmpty()) {
            Toast.makeText(this, "没有可撤销的操作", Toast.LENGTH_SHORT).show();
            return;
        }
        redoStack.add(currentText);
        currentText = undoStack.remove(undoStack.size() - 1);
        editingBlockIndex = -1;
        saveCurrentNote();
        refreshDocument(true);
    }

    private void performRedo() {
        if (redoStack.isEmpty()) {
            Toast.makeText(this, "没有可重做的操作", Toast.LENGTH_SHORT).show();
            return;
        }
        undoStack.add(currentText);
        currentText = redoStack.remove(redoStack.size() - 1);
        editingBlockIndex = -1;
        saveCurrentNote();
        refreshDocument(true);
    }

    private void toggleSourceMode() {
        if (sourceMode) {
            String edited = rawSourceEditor.getText().toString();
            sourceMode = false;
            rawSourceEditor.setVisibility(View.GONE);
            docScroller.setVisibility(View.VISIBLE);
            modeBtn.setText("</> 源码");
            commitNewText(edited, true);
            hideKeyboard(rawSourceEditor);
        } else {
            editingBlockIndex = -1;
            sourceMode = true;
            docScroller.setVisibility(View.GONE);
            rawSourceEditor.setVisibility(View.VISIBLE);
            rawSourceEditor.setText(currentText);
            modeBtn.setText("即时渲染");
        }
    }

    private void applyQuickInsert(String op) {
        String snippet = "";
        if ("ADD_P".equals(op)) snippet = "\n新段落文字\n";
        else if ("H1".equals(op)) snippet = "\n# 一级标题\n";
        else if ("H2".equals(op)) snippet = "\n## 二级标题\n";
        else if ("H3".equals(op)) snippet = "\n### 三级标题\n";
        else if ("BOLD".equals(op)) snippet = " **粗体** ";
        else if ("ITALIC".equals(op)) snippet = " *斜体* ";
        else if ("MARK".equals(op)) snippet = " ==高亮== ";
        else if ("TASK".equals(op)) snippet = "\n- [ ] 新待办任务";
        else if ("BULLET".equals(op)) snippet = "\n- 列表项";
        else if ("QUOTE".equals(op)) snippet = "\n> 引用文字";
        else if ("CALLOUT".equals(op)) snippet = "\n> [!NOTE]\n> 提示内容";
        else if ("CODE".equals(op)) snippet = "\n```rust\nfn example() {}\n```\n";
        else if ("TABLE".equals(op)) snippet = "\n| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n| 内容 | 内容 | 内容 |\n";
        else if ("HR".equals(op)) snippet = "\n---\n";

        if (sourceMode) {
            int start = Math.max(0, rawSourceEditor.getSelectionStart());
            rawSourceEditor.getText().insert(start, snippet);
            currentText = rawSourceEditor.getText().toString();
            saveCurrentNote();
        } else {
            String next = currentText.endsWith("\n") ? currentText + snippet.trim() + "\n" : currentText + "\n" + snippet.trim() + "\n";
            commitNewText(next, true);
            docScroller.post(new Runnable() {
                @Override
                public void run() { docScroller.fullScroll(View.FOCUS_DOWN); }
            });
        }
    }

    // ----- Native rendering backed by Rust mdcore JNI -----

    private void refreshDocument(boolean syncRawEditor) {
        titleLabel.setText(currentFileName);
        if (syncRawEditor && sourceMode) {
            rawSourceEditor.setText(currentText);
        }
        try {
            String jsonStr = nativeParse(currentText, -1);
            JSONObject root = new JSONObject(jsonStr);
            JSONObject view = root.getJSONObject("view");
            lastViewJson = view;

            JSONObject stats = view.getJSONObject("stats");
            int words = stats.optInt("words", 0);
            int chars = stats.optInt("chars", 0);
            int linesCount = stats.optInt("lines", 0);
            int mins = stats.optInt("minutes", 0);
            statsLabel.setText(words + " 词 · " + chars + " 字 · " + linesCount + " 行 · " + mins + " 分钟");

            renderNativeBlocks(view);
        } catch (Exception e) {
            Toast.makeText(this, "解析错误: " + e.getMessage(), Toast.LENGTH_SHORT).show();
        }
    }

    private void renderNativeBlocks(JSONObject view) throws Exception {
        blockContainer.removeAllViews();
        final String[] rawLines = currentText.split("\n", -1);
        JSONArray linesArr = view.getJSONArray("lines");
        JSONArray blocksArr = view.getJSONArray("blocks");
        JSONArray tablesArr = view.optJSONArray("tables");

        for (int bi = 0; bi < blocksArr.length(); bi++) {
            final int blockIdx = bi;
            JSONObject blk = blocksArr.getJSONObject(bi);
            final int start = blk.getInt("start");
            final int end = blk.getInt("end");
            String kind = blk.getString("kind");
            String lang = blk.optString("lang", "");

            if ("blank".equals(kind)) {
                View spacer = new View(this);
                blockContainer.addView(spacer, new LinearLayout.LayoutParams(
                        ViewGroup.LayoutParams.MATCH_PARENT, dp(10)));
                continue;
            }

            // If this block is currently tapped for inline editing, show a native EditText card
            if (editingBlockIndex == blockIdx) {
                blockContainer.addView(buildInlineBlockEditor(rawLines, start, end));
                continue;
            }

            View renderedView;
            if ("heading".equals(kind)) {
                renderedView = buildHeadingView(linesArr.getJSONObject(start), rawLines[start]);
            } else if ("bullet".equals(kind) || "ordered".equals(kind)) {
                renderedView = buildListView(linesArr.getJSONObject(start), rawLines[start], "ordered".equals(kind));
            } else if ("task".equals(kind)) {
                renderedView = buildTaskView(linesArr.getJSONObject(start), rawLines, start);
            } else if ("quote".equals(kind)) {
                renderedView = buildQuoteView(linesArr.getJSONObject(start), rawLines[start]);
            } else if ("fence".equals(kind) || "math".equals(kind)) {
                renderedView = buildCodeOrMathCard(rawLines, start, end, kind, lang);
            } else if ("table".equals(kind)) {
                JSONObject tableObj = findTableAt(tablesArr, start);
                renderedView = tableObj != null
                        ? buildNativeTableView(tableObj, rawLines, start, end)
                        : buildParagraphView(linesArr.getJSONObject(start));
            } else if ("rule".equals(kind)) {
                renderedView = buildRuleView();
            } else if ("toc".equals(kind)) {
                renderedView = buildTocCard(view.optJSONArray("outline"));
            } else {
                renderedView = buildParagraphView(linesArr.getJSONObject(start));
            }

            // Tap any block (except interactive table/checkbox/toc) to edit its markdown in-place
            if (!"table".equals(kind) && !"toc".equals(kind)) {
                renderedView.setOnClickListener(new View.OnClickListener() {
                    @Override
                    public void onClick(View v) {
                        editingBlockIndex = blockIdx;
                        try {
                            renderNativeBlocks(lastViewJson);
                        } catch (Exception ignored) {}
                    }
                });
            }

            blockContainer.addView(renderedView);
        }

        // Extra bottom tap zone to append a new paragraph easily
        TextView addZone = new TextView(this);
        addZone.setText("点击此处继续输入或使用底部工具栏插入块…");
        addZone.setTextColor(fgMuted);
        addZone.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        addZone.setPadding(dp(4), dp(24), dp(4), dp(24));
        addZone.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                applyQuickInsert("ADD_P");
            }
        });
        blockContainer.addView(addZone);
    }

    private View buildInlineBlockEditor(final String[] rawLines, final int start, final int end) {
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(roundRect(bgSecondary, accentCol, 8));
        card.setPadding(dp(12), dp(10), dp(12), dp(10));
        LinearLayout.LayoutParams cardLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        cardLp.topMargin = dp(4);
        cardLp.bottomMargin = dp(4);
        card.setLayoutParams(cardLp);

        StringBuilder sb = new StringBuilder();
        for (int i = start; i <= end && i < rawLines.length; i++) {
            if (i > start) sb.append("\n");
            sb.append(rawLines[i]);
        }

        final EditText editor = new EditText(this);
        editor.setText(sb.toString());
        editor.setTextColor(fgPrimary);
        editor.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        editor.setBackgroundColor(Color.TRANSPARENT);
        editor.setPadding(0, dp(2), 0, dp(8));
        editor.setSelection(editor.getText().length());
        card.addView(editor);

        LinearLayout actions = new LinearLayout(this);
        actions.setOrientation(LinearLayout.HORIZONTAL);
        actions.setGravity(Gravity.END);

        TextView cancelBtn = makeActionChip("取消", new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                editingBlockIndex = -1;
                hideKeyboard(editor);
                refreshDocument(false);
            }
        });
        actions.addView(cancelBtn);

        TextView delBtn = makeActionChip("删除此块", new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                editingBlockIndex = -1;
                hideKeyboard(editor);
                replaceLineRange(rawLines, start, end, null);
            }
        });
        LinearLayout.LayoutParams delLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        delLp.leftMargin = dp(8);
        actions.addView(delBtn, delLp);

        TextView doneBtn = makeActionChip("完成 ✓", new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                editingBlockIndex = -1;
                hideKeyboard(editor);
                replaceLineRange(rawLines, start, end, editor.getText().toString());
            }
        });
        doneBtn.setBackground(roundRect(accentCol, accentCol, 6));
        doneBtn.setTextColor(Color.WHITE);
        LinearLayout.LayoutParams doneLp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        doneLp.leftMargin = dp(8);
        actions.addView(doneBtn, doneLp);

        card.addView(actions);
        editor.setImeOptions(android.view.inputmethod.EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        editor.setSelectAllOnFocus(false);
        editor.requestFocus();
        // Tapping a block near the bottom used to open the keyboard over the editor.
        card.post(new Runnable() {
            @Override
            public void run() {
                if (docScroller != null) {
                    docScroller.smoothScrollTo(0, Math.max(0, card.getTop() - dp(16)));
                }
            }
        });
        return card;
    }

    private void replaceLineRange(String[] rawLines, int start, int end, String replacement) {
        StringBuilder out = new StringBuilder();
        boolean first = true;
        for (int i = 0; i < start && i < rawLines.length; i++) {
            if (!first) out.append("\n");
            out.append(rawLines[i]);
            first = false;
        }
        if (replacement != null) {
            if (!first) out.append("\n");
            out.append(replacement);
            first = false;
        }
        for (int i = end + 1; i < rawLines.length; i++) {
            if (!first) out.append("\n");
            out.append(rawLines[i]);
            first = false;
        }
        commitNewText(out.toString(), true);
    }

    private View buildHeadingView(JSONObject lineObj, String raw) throws Exception {
        int level = 1;
        String trimmed = raw.trim();
        while (level <= 6 && level < trimmed.length() && trimmed.charAt(level) == '#') level++;
        float[] sizes = new float[]{24f, 24f, 20f, 18f, 16.5f, 15.5f, 15f};

        LinearLayout wrap = new LinearLayout(this);
        wrap.setOrientation(LinearLayout.VERTICAL);
        wrap.setPadding(0, dp(level <= 2 ? 14 : 10), 0, dp(4));

        TextView tv = new TextView(this);
        tv.setText(buildSpannableFromRuns(lineObj.getJSONArray("runs"), true));
        tv.setTextColor(fgPrimary);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, sizes[Math.min(level, 6)]);
        tv.setTypeface(Typeface.DEFAULT_BOLD);
        tv.setTextIsSelectable(true);
        wrap.addView(tv);

        if (level <= 2) {
            View line = new View(this);
            line.setBackgroundColor(borderCol);
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT, dp(1));
            lp.topMargin = dp(6);
            wrap.addView(line, lp);
        }
        return wrap;
    }

    private View buildParagraphView(JSONObject lineObj) throws Exception {
        TextView tv = new TextView(this);
        tv.setText(buildSpannableFromRuns(lineObj.getJSONArray("runs"), true));
        tv.setTextColor(fgPrimary);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16.5f);
        tv.setLineSpacing(dp(3), 1.35f);
        tv.setPadding(0, dp(5), 0, dp(5));
        tv.setTextIsSelectable(true);
        return tv;
    }

    private View buildListView(JSONObject lineObj, String raw, boolean ordered) throws Exception {
        int spaces = 0;
        while (spaces < raw.length() && (raw.charAt(spaces) == ' ' || raw.charAt(spaces) == '\t')) {
            spaces += (raw.charAt(spaces) == '\t') ? 4 : 1;
        }
        int level = Math.min(4, spaces / 2);

        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.TOP);
        row.setPadding(dp(level * 18), dp(4), 0, dp(4));

        TextView badge = new TextView(this);
        if (ordered) {
            String t = raw.trim();
            int dot = t.indexOf('.');
            if (dot < 0) dot = t.indexOf(')');
            String num = dot > 0 ? t.substring(0, dot + 1) : "1.";
            badge.setText(num);
            badge.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
            badge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        } else {
            String[] bullets = new String[]{"●", "○", "▪", "–", "–"};
            badge.setText(bullets[level]);
            badge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        }
        badge.setTextColor(accentCol);
        badge.setPadding(0, dp(2), dp(8), 0);
        row.addView(badge);

        TextView body = new TextView(this);
        body.setText(buildSpannableFromRuns(lineObj.getJSONArray("runs"), true));
        body.setTextColor(fgPrimary);
        body.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        body.setLineSpacing(dp(3), 1.15f);
        row.addView(body, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        return row;
    }

    private View buildTaskView(JSONObject lineObj, final String[] rawLines, final int lineIdx) throws Exception {
        final String raw = rawLines[lineIdx];
        int spaces = 0;
        while (spaces < raw.length() && (raw.charAt(spaces) == ' ' || raw.charAt(spaces) == '\t')) {
            spaces += (raw.charAt(spaces) == '\t') ? 4 : 1;
        }
        int level = Math.min(4, spaces / 2);
        final boolean checked = raw.toLowerCase().contains("[x]");

        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(dp(level * 18), dp(2), 0, dp(2));

        CheckBox cb = new CheckBox(this);
        cb.setChecked(checked);
        cb.setOnCheckedChangeListener(new CompoundButton.OnCheckedChangeListener() {
            @Override
            public void onCheckedChanged(CompoundButton buttonView, boolean isChecked) {
                String updated = isChecked
                        ? raw.replaceFirst("\\[[ xX]\\]", "[x]")
                        : raw.replaceFirst("\\[[ xX]\\]", "[ ]");
                replaceLineRange(rawLines, lineIdx, lineIdx, updated);
            }
        });
        row.addView(cb);

        TextView body = new TextView(this);
        SpannableStringBuilder ssb = buildSpannableFromRuns(lineObj.getJSONArray("runs"), true);
        if (checked && ssb.length() > 0) {
            ssb.setSpan(new StrikethroughSpan(), 0, ssb.length(), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
        }
        body.setText(ssb);
        body.setTextColor(checked ? fgMuted : fgPrimary);
        body.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        row.addView(body, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        return row;
    }

    private View buildQuoteView(JSONObject lineObj, String raw) throws Exception {
        int barCol = accentCol;
        int fillCol = bgSecondary;
        String upper = raw.toUpperCase();
        if (upper.contains("[!TIP]")) barCol = Color.parseColor("#1A7F37");
        else if (upper.contains("[!WARNING]")) barCol = Color.parseColor("#BF8700");
        else if (upper.contains("[!CAUTION]")) barCol = Color.parseColor("#CF222E");
        else if (upper.contains("[!IMPORTANT]")) barCol = Color.parseColor("#8250DF");

        LinearLayout wrap = new LinearLayout(this);
        wrap.setOrientation(LinearLayout.HORIZONTAL);
        wrap.setBackground(roundRect(fillCol, 0, 6));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.topMargin = dp(2);
        lp.bottomMargin = dp(2);
        wrap.setLayoutParams(lp);

        View leftStripe = new View(this);
        leftStripe.setBackgroundColor(barCol);
        wrap.addView(leftStripe, new LinearLayout.LayoutParams(dp(4), ViewGroup.LayoutParams.MATCH_PARENT));

        TextView tv = new TextView(this);
        tv.setText(buildSpannableFromRuns(lineObj.getJSONArray("runs"), true));
        tv.setTextColor(fgPrimary);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15.5f);
        tv.setPadding(dp(12), dp(8), dp(12), dp(8));
        wrap.addView(tv, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));
        return wrap;
    }

    private View buildCodeOrMathCard(String[] rawLines, int start, int end, String kind, String lang) {
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(roundRect(bgCode, borderCol, 8));
        card.setPadding(dp(12), dp(10), dp(12), dp(10));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.topMargin = dp(6);
        lp.bottomMargin = dp(6);
        card.setLayoutParams(lp);

        StringBuilder body = new StringBuilder();
        for (int i = start + 1; i <= end && i < rawLines.length; i++) {
            String line = rawLines[i];
            if (i == end && (line.trim().startsWith("```") || line.trim().startsWith("~~~") || line.trim().equals("$$"))) {
                break;
            }
            if (body.length() > 0) body.append("\n");
            body.append(line);
        }
        final String codeText = body.toString();

        LinearLayout header = new LinearLayout(this);
        header.setOrientation(LinearLayout.HORIZONTAL);
        header.setGravity(Gravity.CENTER_VERTICAL);

        TextView badge = new TextView(this);
        badge.setText("math".equals(kind) ? "LaTeX 公式" : (lang.isEmpty() ? "代码" : lang.toUpperCase()));
        badge.setTextColor(accentCol);
        badge.setTextSize(TypedValue.COMPLEX_UNIT_SP, 11);
        badge.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
        header.addView(badge, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f));

        TextView copyBtn = new TextView(this);
        copyBtn.setText("复制");
        copyBtn.setTextColor(fgMuted);
        copyBtn.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        copyBtn.setPadding(dp(8), dp(2), dp(8), dp(2));
        copyBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
                if (cm != null) {
                    cm.setPrimaryClip(ClipData.newPlainText("code", codeText));
                    Toast.makeText(MainActivity.this, "已复制到剪贴板", Toast.LENGTH_SHORT).show();
                }
            }
        });
        header.addView(copyBtn);
        card.addView(header);

        HorizontalScrollView hsv = new HorizontalScrollView(this);
        hsv.setHorizontalScrollBarEnabled(false);
        TextView codeTv = new TextView(this);
        codeTv.setText(codeText);
        codeTv.setTextColor(fgPrimary);
        codeTv.setTypeface(Typeface.MONOSPACE);
        codeTv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        codeTv.setPadding(0, dp(6), 0, dp(2));
        codeTv.setLineSpacing(dp(3), 1.15f);
        hsv.addView(codeTv);
        card.addView(hsv);
        return card;
    }

    private JSONObject findTableAt(JSONArray tables, int start) throws Exception {
        if (tables == null) return null;
        for (int i = 0; i < tables.length(); i++) {
            JSONObject t = tables.getJSONObject(i);
            if (t.getInt("start") == start) return t;
        }
        return null;
    }

    private View buildNativeTableView(JSONObject tableObj, final String[] rawLines, final int start, final int end) throws Exception {
        LinearLayout outer = new LinearLayout(this);
        outer.setOrientation(LinearLayout.VERTICAL);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        lp.topMargin = dp(8);
        lp.bottomMargin = dp(8);
        outer.setLayoutParams(lp);

        HorizontalScrollView hsv = new HorizontalScrollView(this);
        TableLayout table = new TableLayout(this);
        table.setBackground(roundRect(bgPrimary, borderCol, 6));

        JSONArray header = tableObj.getJSONArray("header");
        TableRow headRow = new TableRow(this);
        headRow.setBackgroundColor(bgSecondary);
        for (int c = 0; c < header.length(); c++) {
            JSONObject cellObj = header.getJSONObject(c);
            TextView th = new TextView(this);
            th.setText(buildSpannableFromRuns(cellObj.getJSONArray("runs"), true));
            th.setTextColor(fgPrimary);
            th.setTypeface(Typeface.DEFAULT_BOLD);
            th.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
            th.setPadding(dp(14), dp(10), dp(14), dp(10));
            th.setBackground(roundRect(bgSecondary, borderCol, 0));
            headRow.addView(th);
        }
        table.addView(headRow);

        JSONArray rows = tableObj.getJSONArray("rows");
        for (int r = 0; r < rows.length(); r++) {
            JSONArray rowCells = rows.getJSONArray(r);
            TableRow tr = new TableRow(this);
            for (int c = 0; c < rowCells.length(); c++) {
                JSONObject cellObj = rowCells.getJSONObject(c);
                TextView td = new TextView(this);
                td.setText(buildSpannableFromRuns(cellObj.getJSONArray("runs"), true));
                td.setTextColor(fgPrimary);
                td.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
                td.setPadding(dp(14), dp(9), dp(14), dp(9));
                td.setBackground(roundRect(bgPrimary, borderCol, 0));
                tr.addView(td);
            }
            table.addView(tr);
        }

        hsv.addView(table);
        outer.addView(hsv);

        // Quick table row/edit action bar under the table
        LinearLayout bar = new LinearLayout(this);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setPadding(0, dp(4), 0, 0);

        final int colsCount = header.length();
        TextView addRowBtn = makeActionChip("+ 行", new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                StringBuilder newRow = new StringBuilder("|");
                for (int c = 0; c < colsCount; c++) newRow.append(" 内容 |");
                StringBuilder replaced = new StringBuilder();
                for (int i = start; i <= end && i < rawLines.length; i++) {
                    replaced.append(rawLines[i]).append("\n");
                }
                replaced.append(newRow.toString());
                replaceLineRange(rawLines, start, end, replaced.toString());
            }
        });
        bar.addView(addRowBtn);

        TextView delRowBtn = makeActionChip("− 行", new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                if (end - start <= 2) return;
                StringBuilder replaced = new StringBuilder();
                for (int i = start; i < end && i < rawLines.length; i++) {
                    if (i > start) replaced.append("\n");
                    replaced.append(rawLines[i]);
                }
                replaceLineRange(rawLines, start, end, replaced.toString());
            }
        });
        LinearLayout.LayoutParams dlp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        dlp.leftMargin = dp(6);
        bar.addView(delRowBtn, dlp);

        TextView editTableBtn = makeActionChip("编辑表格源码", new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                showTableEditDialog(rawLines, start, end);
            }
        });
        LinearLayout.LayoutParams elp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        elp.leftMargin = dp(6);
        bar.addView(editTableBtn, elp);

        outer.addView(bar);
        return outer;
    }

    private void showTableEditDialog(final String[] rawLines, final int start, final int end) {
        StringBuilder sb = new StringBuilder();
        for (int i = start; i <= end && i < rawLines.length; i++) {
            if (i > start) sb.append("\n");
            sb.append(rawLines[i]);
        }
        final EditText input = new EditText(this);
        input.setText(sb.toString());
        input.setTypeface(Typeface.MONOSPACE);
        input.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        input.setPadding(dp(16), dp(12), dp(16), dp(12));

        new AlertDialog.Builder(this)
                .setTitle("编辑表格")
                .setView(input)
                .setPositiveButton("保存", new DialogInterface.OnClickListener() {
                    @Override
                    public void onClick(DialogInterface dialog, int which) {
                        replaceLineRange(rawLines, start, end, input.getText().toString());
                    }
                })
                .setNegativeButton("取消", null)
                .show();
    }

    private View buildRuleView() {
        View hr = new View(this);
        hr.setBackgroundColor(borderCol);
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(1));
        lp.topMargin = dp(14);
        lp.bottomMargin = dp(14);
        hr.setLayoutParams(lp);
        return hr;
    }

    private View buildTocCard(JSONArray outline) throws Exception {
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.VERTICAL);
        card.setBackground(roundRect(bgSecondary, borderCol, 8));
        card.setPadding(dp(14), dp(10), dp(14), dp(10));

        TextView title = new TextView(this);
        title.setText("目录");
        title.setTextColor(fgMuted);
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        title.setTypeface(Typeface.DEFAULT_BOLD);
        card.addView(title);

        if (outline != null) {
            for (int i = 0; i < outline.length(); i++) {
                JSONObject h = outline.getJSONObject(i);
                int lv = h.getInt("level");
                TextView item = new TextView(this);
                item.setText(h.getString("text"));
                item.setTextColor(accentCol);
                item.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
                item.setPadding(dp((lv - 1) * 14), dp(4), 0, dp(4));
                card.addView(item);
            }
        }
        return card;
    }

    private SpannableStringBuilder buildSpannableFromRuns(JSONArray runs, boolean hideMarkers) throws Exception {
        SpannableStringBuilder ssb = new SpannableStringBuilder();
        for (int i = 0; i < runs.length(); i++) {
            JSONObject r = runs.getJSONObject(i);
            String cls = r.getString("c");
            String txt = r.getString("t");
            if (hideMarkers && ("md-marker".equals(cls) || "md-checkbox".equals(cls) || "md-url".equals(cls))) {
                continue;
            }
            int start = ssb.length();
            ssb.append(txt);
            int end = ssb.length();
            if (start == end) continue;

            if ("md-strong".equals(cls)) {
                ssb.setSpan(new StyleSpan(Typeface.BOLD), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            } else if ("md-em".equals(cls) || "md-math".equals(cls)) {
                ssb.setSpan(new StyleSpan(Typeface.ITALIC), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            } else if ("md-del".equals(cls)) {
                ssb.setSpan(new StrikethroughSpan(), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                ssb.setSpan(new ForegroundColorSpan(fgMuted), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            } else if ("md-mark".equals(cls)) {
                ssb.setSpan(new BackgroundColorSpan(markBgCol), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            } else if ("md-code".equals(cls)) {
                ssb.setSpan(new TypefaceSpan("monospace"), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                ssb.setSpan(new BackgroundColorSpan(bgCode), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                ssb.setSpan(new RelativeSizeSpan(0.92f), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            } else if ("md-link".equals(cls) || "md-wiki".equals(cls)) {
                ssb.setSpan(new ForegroundColorSpan(accentCol), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                ssb.setSpan(new UnderlineSpan(), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            } else if ("md-callout-tag".equals(cls)) {
                ssb.setSpan(new StyleSpan(Typeface.BOLD), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
                ssb.setSpan(new ForegroundColorSpan(accentCol), start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
            }
        }
        return ssb;
    }

    // ----- Native Outline & File Manager Dialogs -----

    private void showOutlineDialog() {
        try {
            if (lastViewJson == null) return;
            JSONArray outline = lastViewJson.optJSONArray("outline");
            if (outline == null || outline.length() == 0) {
                Toast.makeText(this, "当前文档没有标题", Toast.LENGTH_SHORT).show();
                return;
            }
            final String[] labels = new String[outline.length()];
            final int[] lines = new int[outline.length()];
            for (int i = 0; i < outline.length(); i++) {
                JSONObject h = outline.getJSONObject(i);
                int lv = h.getInt("level");
                StringBuilder prefix = new StringBuilder();
                for (int k = 1; k < lv; k++) prefix.append("    ");
                labels[i] = prefix.toString() + "H" + lv + " · " + h.getString("text");
                lines[i] = h.getInt("line");
            }
            new AlertDialog.Builder(this)
                    .setTitle("文档大纲")
                    .setItems(labels, new DialogInterface.OnClickListener() {
                        @Override
                        public void onClick(DialogInterface dialog, int which) {
                            int targetLine = lines[which];
                            int childIdx = Math.min(targetLine, blockContainer.getChildCount() - 1);
                            View child = blockContainer.getChildAt(Math.max(0, childIdx));
                            if (child != null) {
                                docScroller.smoothScrollTo(0, child.getTop());
                            }
                        }
                    })
                    .show();
        } catch (Exception ignored) {}
    }

    private void showFilesDialog() {
        final File dir = getNotesDir();
        File[] list = dir.listFiles();
        final ArrayList<File> mdFiles = new ArrayList<>();
        if (list != null) {
            for (File f : list) {
                if (f.isFile() && f.getName().endsWith(".md")) mdFiles.add(f);
            }
        }
        String[] items = new String[mdFiles.size() + 1];
        items[0] = "＋ 新建 Markdown 笔记…";
        for (int i = 0; i < mdFiles.size(); i++) {
            items[i + 1] = "📄 " + mdFiles.get(i).getName();
        }
        new AlertDialog.Builder(this)
                .setTitle("本地笔记库")
                .setItems(items, new DialogInterface.OnClickListener() {
                    @Override
                    public void onClick(DialogInterface dialog, int which) {
                        if (which == 0) {
                            promptCreateNote();
                        } else {
                            File chosen = mdFiles.get(which - 1);
                            currentFileName = chosen.getName();
                            currentText = readFileText(chosen);
                            undoStack.clear();
                            redoStack.clear();
                            editingBlockIndex = -1;
                            refreshDocument(true);
                        }
                    }
                })
                .show();
    }

    private void promptCreateNote() {
        final EditText input = new EditText(this);
        input.setHint("输入笔记名称（如：读书笔记）");
        input.setPadding(dp(16), dp(12), dp(16), dp(12));
        new AlertDialog.Builder(this)
                .setTitle("新建笔记")
                .setView(input)
                .setPositiveButton("创建", new DialogInterface.OnClickListener() {
                    @Override
                    public void onClick(DialogInterface dialog, int which) {
                        String name = input.getText().toString().trim();
                        if (name.isEmpty()) name = "新笔记";
                        if (name.contains("/") || name.contains("\\")
                                || ".".equals(name) || "..".equals(name)) {
                            Toast.makeText(MainActivity.this, "名称不能包含路径分隔符",
                                    Toast.LENGTH_LONG).show();
                            return;
                        }
                        if (!name.endsWith(".md")) name += ".md";
                        currentFileName = name;
                        currentText = "# " + name.replace(".md", "") + "\n\n开始编写你的笔记…\n";
                        undoStack.clear();
                        redoStack.clear();
                        editingBlockIndex = -1;
                        saveCurrentNote();
                        refreshDocument(true);
                    }
                })
                .setNegativeButton("取消", null)
                .show();
    }

    private void saveCurrentNote() {
        File f = new File(getNotesDir(), currentFileName);
        if (!writeFileText(f, currentText)) {
            Toast.makeText(this, "保存失败：" + f.getName(), Toast.LENGTH_LONG).show();
        }
    }

    /// Reads a whole note. A single `read()` is allowed to return less than the
    /// file length, and `(int) f.length()` overflows past 2 GB, so the old
    /// version could hand back a truncated note that the next autosave then
    /// wrote over the original.
    private String readFileText(File f) {
        java.io.FileInputStream fis = null;
        try {
            fis = new java.io.FileInputStream(f);
            java.io.ByteArrayOutputStream bos = new java.io.ByteArrayOutputStream(
                    (int) Math.min(Math.max(f.length(), 64L), 8L * 1024 * 1024));
            byte[] buf = new byte[64 * 1024];
            int n;
            while ((n = fis.read(buf)) > 0) {
                bos.write(buf, 0, n);
            }
            return new String(bos.toByteArray(), StandardCharsets.UTF_8);
        } catch (Exception e) {
            android.util.Log.w("mdrs", "read " + f + ": " + e);
            return "";
        } finally {
            if (fis != null) {
                try { fis.close(); } catch (Exception ignored) {}
            }
        }
    }

    /// Writes through a sibling temp file: a failed write no longer truncates
    /// the note it was supposed to replace, and the caller learns about it.
    private boolean writeFileText(File f, String text) {
        File tmp = new File(f.getParentFile(), f.getName() + ".tmp");
        java.io.FileOutputStream fos = null;
        try {
            fos = new java.io.FileOutputStream(tmp);
            fos.write(text.getBytes(StandardCharsets.UTF_8));
            fos.getFD().sync();
            fos.close();
            fos = null;
            if (!tmp.renameTo(f)) {
                // Windows/Android both replace on rename; a pre-existing target
                // that refuses the swap means we must not delete the original.
                if (!f.delete() || !tmp.renameTo(f)) {
                    throw new java.io.IOException("rename failed");
                }
            }
            return true;
        } catch (Exception e) {
            android.util.Log.w("mdrs", "write " + f + ": " + e);
            if (fos != null) {
                try { fos.close(); } catch (Exception ignored) {}
            }
            //noinspection ResultOfMethodCallIgnored
            tmp.delete();
            return false;
        }
    }

    private void hideKeyboard(View v) {
        InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
        if (imm != null && v != null) {
            imm.hideSoftInputFromWindow(v.getWindowToken(), 0);
        }
    }

    @Override
    public void onBackPressed() {
        if (webView != null) {
            webView.evaluateJavascript("(window.__mdrsBack && window.__mdrsBack()) ? '1' : '0'", new ValueCallback<String>() {
                @Override
                public void onReceiveValue(String value) {
                    if (!"\"1\"".equals(value)) finish();
                }
            });
            return;
        }
        if (editingBlockIndex >= 0) {
            editingBlockIndex = -1;
            refreshDocument(false);
            return;
        }
        if (sourceMode) {
            toggleSourceMode();
            return;
        }
        super.onBackPressed();
    }
    /// Hands an http(s) link to the system browser. A markdown link must never
    /// reach file://, intent:// or content://, so the scheme is checked here.
    private void launchExternal(final String url) {
        if (url == null) return;
        String lower = url.toLowerCase(java.util.Locale.ROOT);
        if (!lower.startsWith("http://") && !lower.startsWith("https://")) return;
        runOnUiThread(new Runnable() {
            @Override public void run() {
                try {
                    Intent view = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
                    view.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                    startActivity(view);
                } catch (Throwable t) {
                    Toast.makeText(MainActivity.this, "没有可打开该链接的应用", Toast.LENGTH_SHORT).show();
                }
            }
        });
    }

    /// Delete leftovers that only exist to be handed to the system once:
    /// downloaded installers and the exported PDF. The WebView keeps its own
    /// cache separately, which the settings action clears.
    private void pruneCache() {
        if (!UpdateDownloadService.isRunning()) {
            try {
                File updates = new File(getCacheDir(), "updates");
                File[] apks = updates.listFiles();
                if (apks != null) {
                    for (File f : apks) {
                        if (f.isFile() && (f.getName().endsWith(".apk") || f.getName().endsWith(".part"))) {
                            f.delete();
                        }
                    }
                }
            } catch (Throwable ignored) {
            }
        }
        try {
            File[] cached = getCacheDir().listFiles();
            if (cached != null) {
                for (File f : cached) {
                    if (f.isFile() && f.getName().startsWith("export-out") && f.getName().endsWith(".pdf")) {
                        f.delete();
                    }
                }
            }
        } catch (Throwable ignored) {
        }
    }

    private void updateProgress(final long done, final long total, final long speedBps, final String route) {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (webView != null && alive()) {
                    webView.evaluateJavascript(
                            "window.__mdrsUpdateProgress && window.__mdrsUpdateProgress("
                                    + done + "," + total + "," + speedBps + ","
                                    + org.json.JSONObject.quote(route == null ? "" : route) + ")",
                            null);
                }
            }
        });
    }

    private void updateCancelled() {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (webView != null && alive()) {
                    webView.evaluateJavascript(
                            "window.__mdrsUpdateCancelled && window.__mdrsUpdateCancelled()",
                            null);
                }
            }
        });
    }

    private void updateFailed(final String msg) {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (webView != null && alive()) {
                    webView.evaluateJavascript(
                            "window.__mdrsUpdateFailed && window.__mdrsUpdateFailed("
                                    + org.json.JSONObject.quote(msg == null ? "下载失败" : msg) + ")",
                            null);
                }
            }
        });
    }

    @SuppressWarnings("deprecation")
    private static java.util.Set<String> signingCertSha256s(android.content.pm.PackageInfo info) {
        java.util.Set<String> out = new java.util.HashSet<>();
        if (info == null) return out;
        android.content.pm.Signature[] sigs = null;
        if (android.os.Build.VERSION.SDK_INT >= 28 && info.signingInfo != null) {
            sigs = info.signingInfo.hasMultipleSigners()
                    ? info.signingInfo.getApkContentsSigners()
                    : info.signingInfo.getSigningCertificateHistory();
        } else {
            sigs = info.signatures;
        }
        if (sigs == null) return out;
        try {
            java.security.MessageDigest md = java.security.MessageDigest.getInstance("SHA-256");
            for (android.content.pm.Signature s : sigs) {
                if (s == null) continue;
                byte[] digest = md.digest(s.toByteArray());
                StringBuilder hex = new StringBuilder(64);
                for (byte b : digest) {
                    hex.append(String.format(java.util.Locale.US, "%02x", b));
                }
                out.add(hex.toString());
                md.reset();
            }
        } catch (Throwable ignored) {
        }
        return out;
    }

    @SuppressWarnings("deprecation")
    private boolean verifyDownloadedApk(File apk) {
        if (apk == null || !apk.isFile()) return false;
        try {
            android.content.pm.PackageManager pm = getPackageManager();
            int flags = android.os.Build.VERSION.SDK_INT >= 28
                    ? android.content.pm.PackageManager.GET_SIGNING_CERTIFICATES
                    : android.content.pm.PackageManager.GET_SIGNATURES;
            android.content.pm.PackageInfo archive = pm.getPackageArchiveInfo(apk.getAbsolutePath(), flags);
            if (archive == null || !getPackageName().equals(archive.packageName)) return false;
            android.content.pm.PackageInfo installed = pm.getPackageInfo(getPackageName(), flags);
            java.util.Set<String> expected = signingCertSha256s(installed);
            java.util.Set<String> actual = signingCertSha256s(archive);
            if (expected.isEmpty() || actual.isEmpty()) return false;
            for (String digest : actual) {
                if (expected.contains(digest)) return true;
            }
            return false;
        } catch (Throwable t) {
            return false;
        }
    }

    private void openInstaller(final File apk) {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (!alive()) return;
                if (!verifyDownloadedApk(apk)) {
                    if (apk != null) apk.delete();
                    updateFailed("安装包签名校验失败，已中止安装");
                    return;
                }
                if (!canInstallPackages()) { requestInstallPermission(apk); return; }
                try {
                    Uri uri = Uri.parse("content://" + UpdateProvider.AUTHORITY + "/" + apk.getName());
                    Intent install = new Intent(Intent.ACTION_VIEW);
                    install.setDataAndType(uri, "application/vnd.android.package-archive");
                    install.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                    startActivity(install);
                    if (webView != null) {
                        webView.evaluateJavascript("window.hideDialog && window.hideDialog()", null);
                    }
                } catch (Throwable t) {
                    updateFailed("无法打开安装界面：" + t.getMessage());
                }
            }
        });
    }

    private WebResourceResponse interceptLocalAsset(WebResourceRequest request) {
        Uri u = request.getUrl();
        if (u == null) return null;
        String host = u.getHost();
        if (host == null || !"mdrs.local".equals(host)) return null;
        String path = u.getPath();
        if (path == null || path.equals("/")) return null;
        if ("/api/asset".equals(path)) {
            return serveLocalAsset(u.getQueryParameter("path"));
        }
        if (path.startsWith("/api/")) return null;
        if (path.contains("..")) return null;
        try {
            java.io.InputStream in = getAssets().open("web" + path);
            return new WebResourceResponse(mimeOf(path), null, in);
        } catch (Exception e) {
            return null;
        }
    }

    private String imageMimeOf(String name) {
        if (name == null) return null;
        int dot = name.lastIndexOf('.');
        if (dot < 0 || dot + 1 >= name.length()) return null;
        String ext = name.substring(dot + 1).toLowerCase(java.util.Locale.ROOT);
        if ("png".equals(ext)) return "image/png";
        if ("jpg".equals(ext) || "jpeg".equals(ext)) return "image/jpeg";
        if ("gif".equals(ext)) return "image/gif";
        if ("webp".equals(ext)) return "image/webp";
        if ("svg".equals(ext)) return "image/svg+xml";
        if ("bmp".equals(ext)) return "image/bmp";
        if ("ico".equals(ext)) return "image/x-icon";
        return null;
    }

    private boolean isDocIdInsideRoot(String rootDocId, String docId) {
        if (docId == null || rootDocId == null) return false;
        if (docId.equals(rootDocId)) return true;
        if (rootDocId.endsWith(":")) return docId.startsWith(rootDocId);
        return docId.startsWith(rootDocId + "/");
    }

    private boolean sameSafDoc(Uri a, Uri b) {
        if (a == null || b == null) return false;
        if (a.equals(b)) return true;
        String authA = a.getAuthority();
        String authB = b.getAuthority();
        if (authA != null && authB != null && !authA.equals(authB)) return false;
        try {
            String idA = DocumentsContract.getDocumentId(a);
            String idB = DocumentsContract.getDocumentId(b);
            return idA != null && idA.equals(idB);
        } catch (Throwable ignored) {
            return false;
        }
    }

    private boolean isSafDescendantOrSame(Uri doc, Uri ancestor) {
        if (doc == null || ancestor == null) return false;
        if (sameSafDoc(doc, ancestor)) return true;
        try {
            String docId = DocumentsContract.getDocumentId(doc);
            String ancId = DocumentsContract.getDocumentId(ancestor);
            return isDocIdInsideRoot(ancId, docId);
        } catch (Throwable ignored) {
            return false;
        }
    }

    private String querySafMimeType(Uri uri) {
        if (uri == null) return "";
        Cursor c = null;
        try {
            c = getContentResolver().query(uri, new String[]{
                    DocumentsContract.Document.COLUMN_MIME_TYPE
            }, null, null, null);
            if (c != null && c.moveToFirst()) {
                String m = c.getString(0);
                return m != null ? m : "";
            }
        } catch (Throwable ignored) {
        } finally {
            if (c != null) c.close();
        }
        return "";
    }

    private String parentDocIdOf(Uri treeDoc, String rootDocId, Uri docUri) {
        if (docUri == null) return null;
        try {
            String docId = DocumentsContract.getDocumentId(docUri);
            if (!isDocIdInsideRoot(rootDocId, docId)) return null;
            int slash = docId.lastIndexOf('/');
            if (slash > rootDocId.length()) {
                return docId.substring(0, slash);
            }
            if (slash >= 0) {
                int colon = docId.indexOf(':');
                if (colon >= 0 && slash > colon) {
                    String candidate = docId.substring(0, slash);
                    if (isDocIdInsideRoot(rootDocId, candidate)) return candidate;
                }
            }
            return rootDocId;
        } catch (Throwable ignored) {
            return null;
        }
    }

    private Uri findChildByPath(Uri treeDoc, String startDocId, String[] parts) {
        if (startDocId == null || parts == null || parts.length == 0) return null;
        String curId = startDocId;
        for (int i = 0; i < parts.length; i++) {
            String target = parts[i];
            if (target == null || target.isEmpty() || ".".equals(target)) continue;
            if ("..".equals(target)) return null;
            boolean needDir = i < parts.length - 1;
            String nextId = null;
            Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(treeDoc, curId);
            Cursor c = null;
            try {
                c = getContentResolver().query(children, new String[]{
                        DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                        DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                        DocumentsContract.Document.COLUMN_MIME_TYPE
                }, null, null, null);
                while (c != null && c.moveToNext()) {
                    String cid = c.getString(0);
                    String cname = c.getString(1);
                    String cmime = c.getString(2);
                    boolean isDir = DocumentsContract.Document.MIME_TYPE_DIR.equals(cmime);
                    if (isDir != needDir || cname == null) continue;
                    if (cname.equals(target) || (nextId == null && cname.equalsIgnoreCase(target))) {
                        nextId = cid;
                        if (cname.equals(target)) break;
                    }
                }
            } catch (Throwable ignored) {
                return null;
            } finally {
                if (c != null) c.close();
            }
            if (nextId == null) return null;
            curId = nextId;
        }
        return DocumentsContract.buildDocumentUriUsingTree(treeDoc, curId);
    }

    private Uri findImageRecursive(Uri treeDoc, String rootDocId, String fileName) {
        java.util.ArrayDeque<String> queue = new java.util.ArrayDeque<>();
        queue.add(rootDocId);
        int dirsVisited = 0;
        while (!queue.isEmpty() && dirsVisited < 300) {
            String dirId = queue.poll();
            dirsVisited++;
            Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(treeDoc, dirId);
            Cursor c = null;
            try {
                c = getContentResolver().query(children, new String[]{
                        DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                        DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                        DocumentsContract.Document.COLUMN_MIME_TYPE
                }, null, null, null);
                while (c != null && c.moveToNext()) {
                    String cid = c.getString(0);
                    String cname = c.getString(1);
                    String cmime = c.getString(2);
                    if (cname == null || cname.startsWith(".")) continue;
                    if (DocumentsContract.Document.MIME_TYPE_DIR.equals(cmime)) {
                        queue.add(cid);
                    } else if (cname.equalsIgnoreCase(fileName)) {
                        return DocumentsContract.buildDocumentUriUsingTree(treeDoc, cid);
                    }
                }
            } catch (Throwable ignored) {
            } finally {
                if (c != null) c.close();
            }
        }
        return null;
    }

    private String parentDocIdOfId(String rootDocId, String docId) {
        if (docId == null || rootDocId == null || docId.equals(rootDocId) || !isDocIdInsideRoot(rootDocId, docId)) {
            return null;
        }
        int slash = docId.lastIndexOf('/');
        if (slash > rootDocId.length()) {
            return docId.substring(0, slash);
        }
        return rootDocId;
    }

    private Uri resolveSafAssetUri(String rawPath) {
        String tree = treeRoot();
        if (tree.isEmpty() || rawPath == null) return null;
        if (rawPath.startsWith("content://")) {
            Uri u = Uri.parse(rawPath);
            return isKnownDocument(u) ? u : null;
        }
        String decoded = decodePercentUtf8(rawPath);
        String clean = decoded.replace('\\', '/').trim();
        while (clean.startsWith("/")) clean = clean.substring(1);
        while (clean.startsWith("./")) clean = clean.substring(2);
        if (clean.isEmpty()) return null;

        String[] rawParts = clean.split("/");
        Uri treeDoc = Uri.parse(tree);
        String rootDocId = DocumentsContract.getTreeDocumentId(treeDoc);
        String docParentId = parentDocIdOf(treeDoc, rootDocId, currentDocUri);
        String cacheKey = tree + "|" + (docParentId == null ? "" : docParentId) + "|" + clean.toLowerCase(java.util.Locale.ROOT);
        Uri cached = assetUriCache.get(cacheKey);
        if (cached != null) return cached;

        String startId = docParentId != null ? docParentId : rootDocId;
        int idx = 0;
        boolean climbed = false;
        while (idx < rawParts.length) {
            if (".".equals(rawParts[idx]) || rawParts[idx].isEmpty()) {
                idx++;
            } else if ("..".equals(rawParts[idx])) {
                String up = parentDocIdOfId(rootDocId, startId);
                if (up == null) return null;
                startId = up;
                climbed = true;
                idx++;
            } else {
                break;
            }
        }
        if (idx >= rawParts.length) return null;
        String[] parts = new String[rawParts.length - idx];
        for (int j = 0; j < parts.length; j++) {
            String seg = rawParts[idx + j];
            if ("..".equals(seg) || seg.isEmpty()) return null;
            parts[j] = seg;
        }

        Uri found = findChildByPath(treeDoc, startId, parts);
        if (found == null && !climbed && parts.length == 1 && docParentId != null) {
            for (String sub : ATTACHMENT_DIR_NAMES) {
                found = findChildByPath(treeDoc, docParentId, new String[]{sub, parts[0]});
                if (found != null) break;
            }
            if (found == null) {
                String anc = parentDocIdOfId(rootDocId, docParentId);
                while (anc != null && found == null) {
                    found = findChildByPath(treeDoc, anc, parts);
                    if (found != null) break;
                    for (String sub : ATTACHMENT_DIR_NAMES) {
                        found = findChildByPath(treeDoc, anc, new String[]{sub, parts[0]});
                        if (found != null) break;
                    }
                    anc = parentDocIdOfId(rootDocId, anc);
                }
            }
        }
        if (found == null && !climbed && !rootDocId.equals(docParentId)) {
            found = findChildByPath(treeDoc, rootDocId, parts);
            if (found == null && parts.length == 1) {
                for (String sub : ATTACHMENT_DIR_NAMES) {
                    found = findChildByPath(treeDoc, rootDocId, new String[]{sub, parts[0]});
                    if (found != null) break;
                }
            }
        }
        if (found == null && !climbed && parts.length == 1) {
            found = findImageRecursive(treeDoc, rootDocId, parts[0]);
        }
        if (found != null) {
            assetUriCache.put(cacheKey, found);
        }
        return found;
    }

    private WebResourceResponse serveLocalAsset(String rawPath) {
        if (rawPath == null || rawPath.isEmpty()) return null;
        Uri target = null;
        File privateFile = null;
        String mime;
        if (rawPath.startsWith("content://")) {
            target = Uri.parse(rawPath);
            if (!isKnownDocument(target)) return null;
            String dname = querySafDisplayName(target);
            mime = imageMimeOf(dname);
            if (mime == null) {
                String t = getContentResolver().getType(target);
                if (t != null && t.startsWith("image/")) mime = t;
            }
            if (mime == null) return null;
        } else {
            int fragIdx = rawPath.indexOf('#');
            String noFrag = fragIdx >= 0 ? rawPath.substring(0, fragIdx) : rawPath;
            int queryIdx = noFrag.indexOf('?');
            String noQuery = queryIdx >= 0 ? noFrag.substring(0, queryIdx) : noFrag;
            String decoded = decodePercentUtf8(noQuery).trim();
            mime = imageMimeOf(decoded);
            if (mime == null) return null;
            target = resolveSafAssetUri(decoded);
            if (target == null) {
                String rel = decoded.replace('\\', '/');
                while (rel.startsWith("/")) rel = rel.substring(1);
                while (rel.startsWith("./")) rel = rel.substring(2);
                if (!rel.isEmpty() && !rel.contains("..")) {
                    try {
                        File notesCanon = getNotesDir().getCanonicalFile();
                        File candidate = new File(notesCanon, rel).getCanonicalFile();
                        String rootPrefix = notesCanon.getPath();
                        if (!rootPrefix.endsWith(File.separator)) rootPrefix = rootPrefix + File.separator;
                        if (candidate.getPath().startsWith(rootPrefix) && candidate.isFile()) {
                            privateFile = candidate;
                        }
                    } catch (Throwable ignored) {
                    }
                }
                if (privateFile == null) return null;
            }
        }
        try {
            java.io.InputStream in = privateFile != null
                    ? new java.io.FileInputStream(privateFile)
                    : getContentResolver().openInputStream(target);
            if (in == null) return null;
            WebResourceResponse resp = new WebResourceResponse(mime, null, in);
            java.util.Map<String, String> headers = new java.util.HashMap<>();
            headers.put("Cache-Control", "no-cache");
            headers.put("X-Content-Type-Options", "nosniff");
            if ("image/svg+xml".equals(mime)) {
                headers.put("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; sandbox");
            }
            resp.setResponseHeaders(headers);
            return resp;
        } catch (Throwable t) {
            return null;
        }
    }

    private String findImageRefsSafJson(org.json.JSONObject body) {
        String rawImg = body != null ? body.optString("path", "").trim() : "";
        if (rawImg.isEmpty()) return "{\"error\":\"缺少图片路径\"}";
        String fileName;
        if (rawImg.startsWith("content://")) {
            fileName = querySafDisplayName(Uri.parse(rawImg));
        } else {
            String dec = decodePercentUtf8(rawImg).replace('\\', '/');
            int slash = dec.lastIndexOf('/');
            fileName = slash >= 0 ? dec.substring(slash + 1) : dec;
        }
        fileName = fileName.trim();
        if (fileName.isEmpty()) return "{\"refs\":[]}";
        final String rawLower = fileName.toLowerCase(java.util.Locale.ROOT);
        final String decLower = decodePercentUtf8(fileName).toLowerCase(java.util.Locale.ROOT);

        java.util.List<CachedFileMeta> files = listVaultFilesCached(treeRoot(), 0);
        java.util.List<org.json.JSONObject> hits = new java.util.ArrayList<>();
        if (files != null) {
            for (CachedFileMeta meta : files) {
                if (hits.size() >= 100) break;
                String text;
                CachedNote cached = searchTextCache.get(meta.path);
                if (cached != null && meta.modified > 0 && cached.modified == meta.modified && cached.size == meta.size) {
                    text = cached.text;
                } else {
                    try {
                        text = readUriText(Uri.parse(meta.path));
                    } catch (Throwable ignored) {
                        continue;
                    }
                    if (text.length() <= 256_000) {
                        searchTextCache.put(meta.path, new CachedNote(meta.modified, meta.size, text));
                    }
                }
                int lineStart = 0;
                int li = 0;
                int len = text.length();
                while (lineStart <= len && hits.size() < 100) {
                    int nl = text.indexOf('\n', lineStart);
                    int rawEnd = nl >= 0 ? nl : len;
                    int lineEnd = (rawEnd > lineStart && text.charAt(rawEnd - 1) == '\r') ? rawEnd - 1 : rawEnd;
                    String line = text.substring(lineStart, lineEnd);
                    String lineLower = line.toLowerCase(java.util.Locale.ROOT);
                    boolean match = lineLower.contains(rawLower)
                            || (line.indexOf('%') >= 0 && decodePercentUtf8(line).toLowerCase(java.util.Locale.ROOT).contains(decLower));
                    if (match) {
                        try {
                            org.json.JSONObject o = new org.json.JSONObject();
                            o.put("path", meta.path);
                            o.put("name", meta.name);
                            o.put("line", li);
                            String preview = line.trim();
                            if (preview.length() > 120) preview = preview.substring(0, 120);
                            o.put("preview", preview);
                            hits.add(o);
                        } catch (Throwable ignored) {}
                    }
                    if (nl < 0) break;
                    lineStart = nl + 1;
                    li++;
                }
            }
        }
        try {
            org.json.JSONObject out = new org.json.JSONObject();
            out.put("refs", new org.json.JSONArray(hits));
            out.put("searchRoot", treeRoot());
            return out.toString();
        } catch (Throwable t) {
            return "{\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
        }
    }

    private String locateAssetSafJson(org.json.JSONObject body) {
        String src = body != null ? body.optString("src", "").trim() : "";
        Uri resolved = src.isEmpty() ? null : resolveSafAssetUri(src);
        try {
            org.json.JSONObject out = new org.json.JSONObject();
            out.put("path", resolved != null ? resolved.toString() : "");
            return out.toString();
        } catch (Throwable t) {
            return "{\"path\":\"\"}";
        }
    }

    private String findChildDirId(Uri treeDoc, String parentId, String dirName) {
        Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(treeDoc, parentId);
        Cursor c = null;
        try {
            c = getContentResolver().query(children, new String[]{
                    DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                    DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                    DocumentsContract.Document.COLUMN_MIME_TYPE
            }, null, null, null);
            while (c != null && c.moveToNext()) {
                String cid = c.getString(0);
                String cname = c.getString(1);
                String cmime = c.getString(2);
                if (DocumentsContract.Document.MIME_TYPE_DIR.equals(cmime) && cname != null && cname.equalsIgnoreCase(dirName)) {
                    return cid;
                }
            }
        } catch (Throwable ignored) {
        } finally {
            if (c != null) c.close();
        }
        return null;
    }

    private String ensureSafChildDirId(Uri treeDoc, String parentId, String dirName) throws Exception {
        String existing = findChildDirId(treeDoc, parentId, dirName);
        if (existing != null) return existing;
        Uri parentUri = DocumentsContract.buildDocumentUriUsingTree(treeDoc, parentId);
        Uri created = DocumentsContract.createDocument(
                getContentResolver(), parentUri, DocumentsContract.Document.MIME_TYPE_DIR, dirName);
        if (created == null) throw new java.io.IOException("无法创建目录: " + dirName);
        return DocumentsContract.getDocumentId(created);
    }

    private void copySafBytes(Uri src, Uri dst) throws java.io.IOException {
        try (java.io.InputStream in = getContentResolver().openInputStream(src);
             java.io.OutputStream out = getContentResolver().openOutputStream(dst, "w")) {
            if (in == null || out == null) throw new java.io.IOException("无法读写图片流");
            byte[] buf = new byte[16384];
            int n;
            while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
        }
    }

    private String cleanAssetsSafJson(org.json.JSONObject body) {
        String tree = treeRoot();
        if (tree.isEmpty()) return "{\"error\":\"还没有选择文件夹\"}";
        java.util.List<String> attDirs = new java.util.ArrayList<>();
        org.json.JSONArray arr = body != null ? body.optJSONArray("attachmentDirs") : null;
        if (arr != null) {
            for (int i = 0; i < arr.length(); i++) {
                String raw = arr.optString(i, "").trim();
                if (raw.isEmpty()) continue;
                String clean = sanitizeSingleSegment(raw);
                if (clean == null) return "{\"error\":\"目录名称不合法: " + jsonEscape(raw) + "\"}";
                boolean dup = false;
                for (String existing : attDirs) {
                    if (existing.equalsIgnoreCase(clean)) { dup = true; break; }
                }
                if (!dup) attDirs.add(clean);
            }
        } else {
            for (String d : ATTACHMENT_DIR_NAMES) attDirs.add(d);
        }
        if (attDirs.isEmpty()) {
            return "{\"error\":\"请至少保留一个附件目录名称\"}";
        }
        String trashDir = null;
        boolean hasTrashKey = body != null && body.has("trashDir");
        String rawTrash = hasTrashKey ? body.optString("trashDir", "").trim() : ".trash";
        boolean permDelete = body != null && body.optBoolean("permanentDelete", false);
        if (!rawTrash.isEmpty()) {
            trashDir = sanitizeSingleSegment(rawTrash);
            if (trashDir == null) return "{\"error\":\"回收目录名称不合法: " + jsonEscape(rawTrash) + "\"}";
        } else if (!permDelete) {
            return "{\"error\":\"未设置回收目录，需确认永久删除后才能继续清理\"}";
        }

        Uri treeDoc = Uri.parse(tree);
        String rootDocId = DocumentsContract.getTreeDocumentId(treeDoc);

        // Find all matching attachment folders under the authorized SAF tree.
        java.util.List<String> scanDirIds = new java.util.ArrayList<>();
        java.util.List<String> scanDirNames = new java.util.ArrayList<>();
        java.util.ArrayDeque<String> stack = new java.util.ArrayDeque<>();
        stack.push(rootDocId);
        int dirsVisited = 0;
        while (!stack.isEmpty() && dirsVisited < 500 && scanDirIds.size() < 256) {
            String dirId = stack.pop();
            dirsVisited++;
            Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(treeDoc, dirId);
            Cursor c = null;
            try {
                c = getContentResolver().query(children, new String[]{
                        DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                        DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                        DocumentsContract.Document.COLUMN_MIME_TYPE
                }, null, null, null);
                while (c != null && c.moveToNext()) {
                    String cid = c.getString(0);
                    String cname = c.getString(1);
                    String cmime = c.getString(2);
                    if (cname == null || !DocumentsContract.Document.MIME_TYPE_DIR.equals(cmime)) continue;
                    if (trashDir != null && trashDir.equalsIgnoreCase(cname)) continue;
                    boolean matchAtt = false;
                    for (String ad : attDirs) {
                        if (ad.equalsIgnoreCase(cname)) { matchAtt = true; break; }
                    }
                    if (matchAtt) {
                        scanDirIds.add(cid);
                        scanDirNames.add(cname);
                    } else if (!cname.startsWith(".")) {
                        stack.push(cid);
                    }
                }
            } catch (Throwable ignored) {
            } finally {
                if (c != null) c.close();
            }
        }

        if (scanDirIds.isEmpty()) {
            try {
                org.json.JSONObject out = new org.json.JSONObject();
                out.put("removed", new org.json.JSONArray());
                out.put("scannedDirs", new org.json.JSONArray());
                out.put("trashDir", trashDir != null ? trashDir : "");
                out.put("permanentlyDeleted", trashDir == null);
                out.put("targetPath", "当前文件夹");
                return out.toString();
            } catch (Throwable t) {
                return "{\"removed\":[]}";
            }
        }

        // Gather all markdown text across the SAF vault via uncached, uncapped scan
        // so stale cache or >800 notes never causes live images to be deleted.
        java.util.List<Uri> mdUris = listAllVaultMarkdownUris(treeDoc, rootDocId);
        if (mdUris == null) {
            return "{\"error\":\"扫描笔记失败，已中止清理以防误删\"}";
        }
        StringBuilder allMd = new StringBuilder();
        for (Uri mdUri : mdUris) {
            try {
                allMd.append(readUriText(mdUri)).append('\n');
            } catch (Throwable t) {
                return "{\"error\":\"读取笔记失败，已中止清理以防误删\"}";
            }
        }
        try {
            org.json.JSONObject boot = new org.json.JSONObject(nativeApi("GET", "/api/boot", ""));
            String activeText = boot.optString("text", "");
            if (!activeText.isEmpty()) {
                allMd.append(activeText).append('\n');
            }
        } catch (Throwable ignored) {
        }
        String allMdLower = allMd.toString().toLowerCase(java.util.Locale.ROOT);
        String allMdDecLower = decodePercentUtf8(allMd.toString()).toLowerCase(java.util.Locale.ROOT);

        long stamp = System.currentTimeMillis() / 1000L;
        java.util.List<String> removed = new java.util.ArrayList<>();
        for (int i = 0; i < scanDirIds.size(); i++) {
            String attId = scanDirIds.get(i);
            String attName = scanDirNames.get(i);
            String trashChildId = null;
            Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(treeDoc, attId);
            java.util.List<String[]> fileEntries = new java.util.ArrayList<>();
            java.util.Set<String> existingTrashNames = new java.util.HashSet<>();
            Cursor c = null;
            try {
                c = getContentResolver().query(children, new String[]{
                        DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                        DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                        DocumentsContract.Document.COLUMN_MIME_TYPE
                }, null, null, null);
                while (c != null && c.moveToNext()) {
                    String cid = c.getString(0);
                    String cname = c.getString(1);
                    String cmime = c.getString(2);
                    if (cname == null) continue;
                    if (DocumentsContract.Document.MIME_TYPE_DIR.equals(cmime)) {
                        if (trashDir != null && trashDir.equalsIgnoreCase(cname)) {
                            trashChildId = cid;
                        }
                        continue;
                    }
                    if (cname.startsWith(".") || imageMimeOf(cname) == null) continue;
                    fileEntries.add(new String[]{cid, cname, cmime});
                }
            } catch (Throwable ignored) {
            } finally {
                if (c != null) c.close();
            }

            if (trashChildId != null) {
                Uri tChildren = DocumentsContract.buildChildDocumentsUriUsingTree(treeDoc, trashChildId);
                Cursor tc = null;
                try {
                    tc = getContentResolver().query(tChildren, new String[]{
                            DocumentsContract.Document.COLUMN_DISPLAY_NAME
                    }, null, null, null);
                    while (tc != null && tc.moveToNext()) {
                        String tn = tc.getString(0);
                        if (tn != null) existingTrashNames.add(tn.toLowerCase(java.util.Locale.ROOT));
                    }
                } catch (Throwable ignored) {
                } finally {
                    if (tc != null) tc.close();
                }
            }

            for (String[] fe : fileEntries) {
                String fid = fe[0];
                String fname = fe[1];
                String fmime = fe[2] != null ? fe[2] : "application/octet-stream";
                String fl = fname.toLowerCase(java.util.Locale.ROOT);
                if (allMdLower.contains(fl) || allMdDecLower.contains(fl)) continue;
                Uri srcUri = DocumentsContract.buildDocumentUriUsingTree(treeDoc, fid);
                try {
                    if (trashDir != null) {
                        if (trashChildId == null) {
                            trashChildId = ensureSafChildDirId(treeDoc, attId, trashDir);
                        }
                        String destName = stamp + "-" + fname;
                        int seq = 1;
                        while (existingTrashNames.contains(destName.toLowerCase(java.util.Locale.ROOT))) {
                            destName = stamp + "-" + seq + "-" + fname;
                            seq++;
                        }
                        existingTrashNames.add(destName.toLowerCase(java.util.Locale.ROOT));
                        Uri trashUri = DocumentsContract.buildDocumentUriUsingTree(treeDoc, trashChildId);
                        Uri created = DocumentsContract.createDocument(getContentResolver(), trashUri, fmime, destName);
                        if (created == null) continue;
                        try {
                            copySafBytes(srcUri, created);
                        } catch (Throwable copyErr) {
                            try {
                                DocumentsContract.deleteDocument(getContentResolver(), created);
                            } catch (Throwable ignored) {}
                            continue;
                        }
                        if (DocumentsContract.deleteDocument(getContentResolver(), srcUri)) {
                            removed.add(scanDirIds.size() == 1 ? fname : (attName + "/" + fname));
                        }
                    } else {
                        if (DocumentsContract.deleteDocument(getContentResolver(), srcUri)) {
                            removed.add(scanDirIds.size() == 1 ? fname : (attName + "/" + fname));
                        }
                    }
                } catch (Throwable ignored) {}
            }
        }
        assetUriCache.clear();
        try {
            org.json.JSONObject out = new org.json.JSONObject();
            out.put("removed", new org.json.JSONArray(removed));
            out.put("scannedDirs", new org.json.JSONArray(scanDirNames));
            out.put("trashDir", trashDir != null ? trashDir : "");
            out.put("permanentlyDeleted", trashDir == null);
            return out.toString();
        } catch (Throwable t) {
            return "{\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
        }
    }

    private java.util.List<Uri> listAllVaultMarkdownUris(Uri treeDoc, String rootDocId) {
        java.util.List<Uri> out = new java.util.ArrayList<>();
        java.util.ArrayDeque<String> stack = new java.util.ArrayDeque<>();
        stack.push(rootDocId);
        while (!stack.isEmpty()) {
            String dirId = stack.pop();
            Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(treeDoc, dirId);
            java.util.List<String> subDirs = new java.util.ArrayList<>();
            Cursor c = null;
            try {
                c = getContentResolver().query(children, new String[]{
                        DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                        DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                        DocumentsContract.Document.COLUMN_MIME_TYPE
                }, null, null, null);
                if (c == null) return null;
                while (c.moveToNext()) {
                    String cid = c.getString(0);
                    String cname = c.getString(1);
                    String cmime = c.getString(2);
                    if (cname == null || cname.startsWith(".")) continue;
                    if (DocumentsContract.Document.MIME_TYPE_DIR.equals(cmime)) {
                        if (!isAttachmentDirName(cname)) subDirs.add(cid);
                    } else if (isMarkdownName(cname)) {
                        out.add(DocumentsContract.buildDocumentUriUsingTree(treeDoc, cid));
                    }
                }
            } catch (Throwable t) {
                return null;
            } finally {
                if (c != null) c.close();
            }
            for (int i = subDirs.size() - 1; i >= 0; i--) {
                stack.push(subDirs.get(i));
            }
        }
        return out;
    }

    private String computeDocIdRelativePath(String rootDocId, String fromDocId, String toDocId) {
        if (!isDocIdInsideRoot(rootDocId, fromDocId) || !isDocIdInsideRoot(rootDocId, toDocId)) {
            return "";
        }
        String fSub = fromDocId.substring(rootDocId.length());
        String tSub = toDocId.substring(rootDocId.length());
        while (fSub.startsWith("/")) fSub = fSub.substring(1);
        while (tSub.startsWith("/")) tSub = tSub.substring(1);
        String[] fp = fSub.isEmpty() ? new String[0] : fSub.split("/");
        String[] tp = tSub.isEmpty() ? new String[0] : tSub.split("/");
        int common = 0;
        while (common < fp.length && common < tp.length && fp[common].equals(tp[common])) {
            common++;
        }
        StringBuilder sb = new StringBuilder();
        for (int i = common; i < fp.length; i++) {
            if (sb.length() > 0) sb.append('/');
            sb.append("..");
        }
        for (int i = common; i < tp.length; i++) {
            if (sb.length() > 0) sb.append('/');
            sb.append(tp[i]);
        }
        return sb.toString();
    }

    private static final class SafDirTarget {
        String docId;
        String displayRel;
        String pendingSubDir;
        SafDirTarget(String docId, String displayRel, String pendingSubDir) {
            this.docId = docId;
            this.displayRel = displayRel;
            this.pendingSubDir = pendingSubDir;
        }
    }

    private SafDirTarget resolveSafSaveDirTarget(Uri treeDoc, String rootDocId, String docParentId, String saveMode, String saveDir) {
        String baseId = docParentId != null ? docParentId : rootDocId;
        if ("vault".equals(saveMode)) {
            String seg = sanitizeSingleSegment(saveDir);
            if (seg == null) seg = "attachment";
            String existing = findChildDirId(treeDoc, rootDocId, seg);
            String targetId = existing != null ? existing : (rootDocId + "/" + seg);
            String rel = existing != null
                    ? computeDocIdRelativePath(rootDocId, baseId, existing)
                    : computeDocIdRelativePath(rootDocId, baseId, targetId);
            return new SafDirTarget(existing != null ? existing : rootDocId, rel, existing != null ? null : seg);
        }
        if ("sub".equals(saveMode)) {
            String seg = sanitizeSingleSegment(saveDir);
            if (seg == null) seg = "assets";
            String existing = findChildDirId(treeDoc, baseId, seg);
            return new SafDirTarget(existing != null ? existing : baseId, seg, existing != null ? null : seg);
        }
        // "auto": probe current doc folder, then walk ancestors up to rootDocId
        for (String sub : ATTACHMENT_DIR_NAMES) {
            String foundId = findChildDirId(treeDoc, baseId, sub);
            if (foundId != null) {
                return new SafDirTarget(foundId, sub, null);
            }
        }
        String anc = parentDocIdOfId(rootDocId, baseId);
        while (anc != null) {
            for (String sub : ATTACHMENT_DIR_NAMES) {
                String foundId = findChildDirId(treeDoc, anc, sub);
                if (foundId != null) {
                    return new SafDirTarget(foundId, computeDocIdRelativePath(rootDocId, baseId, foundId), null);
                }
            }
            anc = parentDocIdOfId(rootDocId, anc);
        }
        String assetsId = findChildDirId(treeDoc, baseId, "assets");
        return new SafDirTarget(assetsId != null ? assetsId : baseId, "assets", assetsId != null ? null : "assets");
    }

    private String resolveSafImageSaveDirJson(org.json.JSONObject body) {
        String tree = treeRoot();
        if (tree.isEmpty()) return "{\"error\":\"还没有选择文件夹\"}";
        Uri treeDoc = Uri.parse(tree);
        String rootDocId = DocumentsContract.getTreeDocumentId(treeDoc);
        String docParentId = parentDocIdOf(treeDoc, rootDocId, currentDocUri);
        String saveMode = body != null ? body.optString("saveMode", "auto").trim() : "auto";
        String saveDir = body != null ? body.optString("saveDir", "").trim() : "";
        SafDirTarget target = resolveSafSaveDirTarget(treeDoc, rootDocId, docParentId, saveMode, saveDir);
        String rel = target.displayRel != null ? target.displayRel : "";
        try {
            org.json.JSONObject out = new org.json.JSONObject();
            out.put("dir", rel.isEmpty() ? "assets" : rel);
            out.put("relDir", rel);
            return out.toString();
        } catch (Throwable t) {
            return "{\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
        }
    }

    private String saveSafImageJson(org.json.JSONObject body) {
        String tree = treeRoot();
        if (tree.isEmpty()) return "{\"error\":\"还没有选择文件夹\"}";
        String data = body != null ? body.optString("data", "") : "";
        String rawName = body != null ? body.optString("name", "image.png") : "image.png";
        String customFileName = body != null ? body.optString("fileName", "").trim() : "";
        String saveMode = body != null ? body.optString("saveMode", "auto").trim() : "auto";
        String saveDir = body != null ? body.optString("saveDir", "").trim() : "";
        String linkStyle = body != null ? body.optString("linkStyle", "markdown").trim() : "markdown";

        int comma = data.indexOf(";base64,");
        String b64 = comma >= 0 ? data.substring(comma + 8) : data;
        byte[] bytes;
        try {
            bytes = android.util.Base64.decode(b64, android.util.Base64.DEFAULT);
        } catch (Throwable t) {
            return "{\"error\":\"无效的图片数据\"}";
        }
        if (bytes == null || bytes.length == 0) return "{\"error\":\"无效的图片数据\"}";

        String ext = "png";
        String extProbe = !customFileName.isEmpty() ? customFileName : rawName;
        int dot = extProbe.lastIndexOf('.');
        if (dot >= 0 && dot + 1 < extProbe.length()) {
            String candidateExt = extProbe.substring(dot + 1).toLowerCase(java.util.Locale.ROOT);
            if (imageMimeOf("a." + candidateExt) != null) ext = candidateExt;
        } else if (!customFileName.isEmpty()) {
            int rdot = rawName.lastIndexOf('.');
            if (rdot >= 0 && rdot + 1 < rawName.length()) {
                String candidateExt = rawName.substring(rdot + 1).toLowerCase(java.util.Locale.ROOT);
                if (imageMimeOf("a." + candidateExt) != null) ext = candidateExt;
            }
        }
        String mime = imageMimeOf("a." + ext);
        if (mime == null) mime = "image/png";

        Uri treeDoc = Uri.parse(tree);
        String rootDocId = DocumentsContract.getTreeDocumentId(treeDoc);
        String docParentId = parentDocIdOf(treeDoc, rootDocId, currentDocUri);
        SafDirTarget target = resolveSafSaveDirTarget(treeDoc, rootDocId, docParentId, saveMode, saveDir);
        try {
            String dirId = target.docId;
            if (target.pendingSubDir != null) {
                dirId = ensureSafChildDirId(treeDoc, dirId, target.pendingSubDir);
            }
            java.util.Set<String> existingNames = new java.util.HashSet<>();
            Uri dirChildren = DocumentsContract.buildChildDocumentsUriUsingTree(treeDoc, dirId);
            Cursor c = null;
            try {
                c = getContentResolver().query(dirChildren, new String[]{DocumentsContract.Document.COLUMN_DISPLAY_NAME}, null, null, null);
                while (c != null && c.moveToNext()) {
                    String n = c.getString(0);
                    if (n != null) existingNames.add(n.toLowerCase(java.util.Locale.ROOT));
                }
            } catch (Throwable ignored) {
            } finally {
                if (c != null) c.close();
            }

            long ts = System.currentTimeMillis();
            String finalName;
            if (!customFileName.isEmpty()) {
                String rawStem = customFileName;
                int cdot = customFileName.lastIndexOf('.');
                if (cdot > 0 && imageMimeOf(customFileName) != null) {
                    rawStem = customFileName.substring(0, cdot);
                }
                String stem = sanitizeImageStem(rawStem);
                if (stem.isEmpty()) stem = "img-" + ts;
                finalName = stem + "." + ext;
                int seq = 1;
                while (existingNames.contains(finalName.toLowerCase(java.util.Locale.ROOT))) {
                    finalName = stem + "-" + seq + "." + ext;
                    seq++;
                }
            } else {
                finalName = "img-" + ts + "." + ext;
            }

            Uri dirUri = DocumentsContract.buildDocumentUriUsingTree(treeDoc, dirId);
            Uri created = DocumentsContract.createDocument(getContentResolver(), dirUri, mime, finalName);
            if (created == null) return "{\"error\":\"保存图片失败\"}";
            try (java.io.OutputStream out = getContentResolver().openOutputStream(created, "w")) {
                if (out == null) return "{\"error\":\"无法写入图片文件\"}";
                out.write(bytes);
            }
            String actualName = querySafDisplayName(created);
            if (actualName != null && !actualName.isEmpty()) {
                finalName = actualName;
            }
            assetUriCache.clear();
            String relDir = target.displayRel != null ? target.displayRel : "";
            String relPath = relDir.isEmpty() ? finalName : (relDir + "/" + finalName);
            String mdUrl = relPath
                    .replace("%", "%25")
                    .replace(" ", "%20")
                    .replace("#", "%23")
                    .replace("?", "%3F")
                    .replace("(", "%28")
                    .replace(")", "%29")
                    .replace("[", "%5B")
                    .replace("]", "%5D");
            boolean isWiki = "wiki".equalsIgnoreCase(linkStyle);
            String url = isWiki ? finalName : mdUrl;
            String markdown = isWiki ? ("![[" + finalName + "]]") : ("![](" + mdUrl + ")");
            org.json.JSONObject out = new org.json.JSONObject();
            out.put("url", url);
            out.put("markdown", markdown);
            out.put("path", created.toString());
            out.put("dir", relDir.isEmpty() ? finalName : relDir);
            out.put("fileName", finalName);
            return out.toString();
        } catch (Throwable t) {
            return "{\"error\":\"" + jsonEscape(t.getMessage()) + "\"}";
        }
    }

    private void notifyPdfDone(final boolean ok, final String msg) {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (webView != null && alive()) {
                    webView.evaluateJavascript(
                            "window.__mdrsPdfDone && window.__mdrsPdfDone(" + (ok ? "true" : "false")
                                    + ",\"" + jsonEscape(msg) + "\")",
                            null);
                }
            }
        });
    }

    private void renderDirectPdf(final String optsJson) {
        String html = "";
        String pageSize = "A4";
        boolean landscape = false;
        int marginTopMm = 22;
        int marginRightMm = 22;
        int marginBottomMm = 22;
        int marginLeftMm = 22;
        boolean headerFooter = true;
        String titleText = (currentDocName == null || currentDocName.isEmpty())
                ? "点墨文档"
                : currentDocName.replaceAll("\\.[^.]+$", "");
        String fileName = titleText + ".pdf";
        try {
            JSONObject opts = new JSONObject(optsJson);
            opts.put("preview", false);
            pageSize = opts.optString("pageSize", "A4");
            landscape = opts.optBoolean("landscape", false);
            int baseMargin = Math.max(0, Math.min(45, opts.optInt("marginMm", 22)));
            marginTopMm = Math.max(0, Math.min(45, opts.optInt("marginTop", baseMargin)));
            marginRightMm = Math.max(0, Math.min(45, opts.optInt("marginRight", baseMargin)));
            marginBottomMm = Math.max(0, Math.min(45, opts.optInt("marginBottom", baseMargin)));
            marginLeftMm = Math.max(0, Math.min(45, opts.optInt("marginLeft", baseMargin)));
            headerFooter = opts.optBoolean("headerFooter", true);
            String customTitle = opts.optString("title", "").trim();
            if (!customTitle.isEmpty()) titleText = customTitle;
            String customFile = opts.optString("fileName", "").trim();
            if (!customFile.isEmpty()) {
                fileName = customFile.toLowerCase(java.util.Locale.ROOT).endsWith(".pdf")
                        ? customFile : (customFile + ".pdf");
            }
            JSONObject res = new JSONObject(nativeApi("POST", "/api/export/pdf-preview", opts.toString()));
            html = res.optString("html", "");
        } catch (Throwable t) {
            notifyPdfDone(false, "准备 PDF 内容失败：" + t.getMessage());
            return;
        }
        if (html.isEmpty()) {
            notifyPdfDone(false, "PDF 内容为空");
            return;
        }

        int baseW = 595, baseH = 842; // A4 @ 72pt/in
        String upper = pageSize.toUpperCase(java.util.Locale.ROOT);
        if ("LETTER".equals(upper)) { baseW = 612; baseH = 792; }
        else if ("LEGAL".equals(upper)) { baseW = 612; baseH = 1008; }
        else if ("A5".equals(upper)) { baseW = 420; baseH = 595; }
        else if ("A3".equals(upper)) { baseW = 842; baseH = 1191; }
        final int pageW = landscape ? baseH : baseW;
        final int pageH = landscape ? baseW : baseH;
        final int marginTopPt = Math.round(marginTopMm * 72f / 25.4f);
        final int marginRightPt = Math.round(marginRightMm * 72f / 25.4f);
        final int marginBottomPt = Math.round(marginBottomMm * 72f / 25.4f);
        final int marginLeftPt = Math.round(marginLeftMm * 72f / 25.4f);
        final int headerPad = headerFooter ? Math.max(marginTopPt, 28) : marginTopPt;
        final int footerPad = headerFooter ? Math.max(marginBottomPt, 26) : marginBottomPt;
        final int contentW = Math.max(120, pageW - marginLeftPt - marginRightPt);
        final int contentH = Math.max(120, pageH - headerPad - footerPad);
        final float density = Math.max(1f, getResources().getDisplayMetrics().density);
        final int cssW = Math.max(240, Math.round(contentW * 96f / 72f));
        final int cssPageH = Math.max(240, Math.round(contentH * 96f / 72f));
        final int viewW = Math.max(240, Math.round(cssW * density));
        final int viewPageH = Math.max(240, Math.round(cssPageH * density));
        final String finalHtml = html;
        final boolean finalHf = headerFooter;
        final String finalTitle = titleText;
        final String finalFileName = fileName;

        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (!alive() || webHost == null) {
                    notifyPdfDone(false, "页面已关闭");
                    return;
                }
                try {
                    if (activeExportWebView != null) {
                        WebView prev = activeExportWebView;
                        activeExportWebView = null;
                        cleanupExportView(prev);
                    }
                    final WebView exportView = new WebView(MainActivity.this);
                    activeExportWebView = exportView;
                    exportView.setVisibility(View.INVISIBLE);
                    exportView.setBackgroundColor(Color.WHITE);
                    WebSettings es = exportView.getSettings();
                    es.setJavaScriptEnabled(true);
                    es.setAllowFileAccess(false);
                    es.setAllowContentAccess(false);
                    es.setTextZoom(100);

                    FrameLayout.LayoutParams lp = new FrameLayout.LayoutParams(viewW, viewPageH);
                    webHost.addView(exportView, 0, lp);

                    exportView.setWebViewClient(new WebViewClient() {
                        private boolean handled = false;

                        @Override
                        public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
                            return interceptLocalAsset(request);
                        }

                        @Override
                        public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
                            if (request != null && request.isForMainFrame() && !handled) {
                                handled = true;
                                cleanupExportView(exportView);
                                notifyPdfDone(false, "PDF 渲染加载失败");
                            }
                        }

                        @Override
                        public void onPageFinished(WebView view, String url) {
                            if (handled) return;
                            handled = true;
                            final long deadline = android.os.SystemClock.uptimeMillis() + 2600L;
                            final Runnable runPaginate = new Runnable() {
                                @Override public void run() {
                                    if (!alive()) {
                                        cleanupExportView(exportView);
                                        return;
                                    }
                                    String paginateJs = "(function(){var ph=" + cssPageH
                                            + ";var els=document.querySelectorAll('h1,h2,h3,h4,h5,h6,p,li,tr,pre,blockquote,img,.pdf-toc,.pdf-math-block');"
                                            + "for(var i=0;i<els.length;i++){var e=els[i];var r=e.getBoundingClientRect();"
                                            + "var top=r.top+window.scrollY;var bot=top+r.height;"
                                            + "if(r.height>0&&r.height<ph*0.85&&Math.floor(top/ph)!==Math.floor((bot-1)/ph)){"
                                            + "var nextTop=(Math.floor(top/ph)+1)*ph;var pad=nextTop-top;"
                                            + "if(pad>0&&pad<ph){var cur=parseFloat(getComputedStyle(e).marginTop)||0;e.style.marginTop=(cur+pad)+'px';}}}"
                                            + "return Math.max(ph,document.documentElement.scrollHeight);})();";
                                    exportView.evaluateJavascript(paginateJs, new ValueCallback<String>() {
                                        @Override public void onReceiveValue(String val) {
                                            int totalCssH = cssPageH;
                                            try {
                                                totalCssH = Math.max(cssPageH, (int) Math.ceil(Double.parseDouble(val)));
                                            } catch (Throwable ignored) {
                                            }
                                            drawWebViewToPdf(exportView, viewW, viewPageH, cssPageH, totalCssH, density,
                                                    pageW, pageH, marginLeftPt, headerPad, contentW, contentH,
                                                    finalHf, finalTitle, finalFileName);
                                        }
                                    });
                                }
                            };
                            final Runnable[] pollRef = new Runnable[1];
                            pollRef[0] = new Runnable() {
                                @Override public void run() {
                                    if (!alive()) {
                                        cleanupExportView(exportView);
                                        return;
                                    }
                                    String readyJs = "(function(){if(!window.__pdfReady)return '0';"
                                            + "if(document.fonts&&document.fonts.status==='loading')return '0';"
                                            + "var imgs=document.images;for(var i=0;i<imgs.length;i++){if(!imgs[i].complete)return '0';}"
                                            + "return '1';})();";
                                    exportView.evaluateJavascript(readyJs, new ValueCallback<String>() {
                                        @Override public void onReceiveValue(String res) {
                                            if ("\"1\"".equals(res) || "1".equals(res)
                                                    || android.os.SystemClock.uptimeMillis() >= deadline) {
                                                exportView.postDelayed(runPaginate, 60);
                                            } else {
                                                exportView.postDelayed(pollRef[0], 100);
                                            }
                                        }
                                    });
                                }
                            };
                            exportView.postDelayed(pollRef[0], 120);
                        }
                    });
                    exportView.loadDataWithBaseURL("https://mdrs.local/", finalHtml, "text/html", "utf-8", null);
                } catch (Throwable t) {
                    notifyPdfDone(false, "渲染 PDF 失败：" + t.getMessage());
                }
            }
        });
    }

    private void cleanupExportView(WebView exportView) {
        if (exportView == null) return;
        if (activeExportWebView == exportView) {
            activeExportWebView = null;
        }
        try {
            if (webHost != null) webHost.removeView(exportView);
        } catch (Throwable ignored) {
        }
        destroyWebView(exportView);
    }

    private void drawWebViewToPdf(
            WebView exportView, int viewW, int viewPageH, int cssPageH, int totalCssH, float density,
            int pageW, int pageH, int marginLeftPt, int headerPad, int contentW, int contentH,
            boolean headerFooter, String titleText, final String fileName) {
        final PdfDocument pdf = new PdfDocument();
        try {
            int totalViewH = Math.max(viewPageH, Math.round(totalCssH * density));
            int wSpec = View.MeasureSpec.makeMeasureSpec(viewW, View.MeasureSpec.EXACTLY);
            int hSpec = View.MeasureSpec.makeMeasureSpec(totalViewH, View.MeasureSpec.EXACTLY);
            exportView.measure(wSpec, hSpec);
            exportView.layout(0, 0, viewW, totalViewH);

            int pageCount = Math.max(1, (int) Math.ceil(totalCssH / (double) cssPageH));
            float invScale = 72f / (96f * density);
            Paint metaPaint = new Paint(Paint.ANTI_ALIAS_FLAG);
            metaPaint.setColor(0xFF7A828E);
            metaPaint.setTextSize(8.5f);

            for (int p = 0; p < pageCount; p++) {
                PdfDocument.Page page = pdf.startPage(
                        new PdfDocument.PageInfo.Builder(pageW, pageH, p + 1).create());
                Canvas c = page.getCanvas();
                c.drawColor(Color.WHITE);
                c.save();
                c.clipRect(marginLeftPt, headerPad, marginLeftPt + contentW, headerPad + contentH);
                c.translate(marginLeftPt, headerPad - p * contentH);
                c.scale(invScale, invScale);
                exportView.draw(c);
                c.restore();

                if (headerFooter) {
                    if (p > 0 && titleText != null && !titleText.isEmpty()) {
                        metaPaint.setTextAlign(Paint.Align.LEFT);
                        String clippedTitle = android.text.TextUtils.ellipsize(
                                titleText,
                                new android.text.TextPaint(metaPaint),
                                contentW,
                                android.text.TextUtils.TruncateAt.END
                        ).toString();
                        c.drawText(clippedTitle, marginLeftPt, Math.max(14f, headerPad - 8f), metaPaint);
                    }
                    metaPaint.setTextAlign(Paint.Align.CENTER);
                    c.drawText((p + 1) + " / " + pageCount, pageW / 2f, pageH - 10f, metaPaint);
                }
                pdf.finishPage(page);
            }

            cleanupExportView(exportView);
            new Thread(new Runnable() {
                @Override public void run() {
                    final File outFile = new File(getCacheDir(), "export-out-" + System.currentTimeMillis() + ".pdf");
                    try (FileOutputStream fos = new FileOutputStream(outFile)) {
                        pdf.writeTo(fos);
                    } catch (final Throwable t) {
                        outFile.delete();
                        notifyPdfDone(false, "写入 PDF 失败：" + t.getMessage());
                        return;
                    } finally {
                        try { pdf.close(); } catch (Throwable ignored) {}
                    }
                    runOnUiThread(new Runnable() {
                        @Override public void run() {
                            if (!alive()) {
                                outFile.delete();
                                return;
                            }
                            if (pendingExportPdfFile != null && !pendingExportPdfFile.equals(outFile)) {
                                pendingExportPdfFile.delete();
                            }
                            pendingExportPdfFile = outFile;
                            try {
                                Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
                                intent.addCategory(Intent.CATEGORY_OPENABLE);
                                intent.setType("application/pdf");
                                intent.putExtra(Intent.EXTRA_TITLE, fileName);
                                startActivityForResult(intent, REQ_EXPORT_PDF);
                            } catch (Throwable t) {
                                pendingExportPdfFile = null;
                                outFile.delete();
                                notifyPdfDone(false, "无法打开保存界面：" + t.getMessage());
                            }
                        }
                    });
                }
            }, "mdrs-pdf-write").start();
        } catch (Throwable t) {
            try { pdf.close(); } catch (Throwable ignored) {}
            cleanupExportView(exportView);
            notifyPdfDone(false, "生成 PDF 失败：" + t.getMessage());
        }
    }

    private void notifyExportDone(final boolean ok, final String msg) {
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (!alive()) return;
                if (!ok && msg != null && !msg.isEmpty()) {
                    Toast.makeText(MainActivity.this, msg, Toast.LENGTH_LONG).show();
                }
                if (webView != null) {
                    webView.evaluateJavascript(
                            "window.__mdrsExportDone && window.__mdrsExportDone(" + (ok ? "true" : "false")
                                    + ", " + org.json.JSONObject.quote(msg == null ? "" : msg) + ")",
                            null);
                }
            }
        });
    }

    private void renderDirectDocx(String optsJson) {
        String b64 = "";
        String fileName = ((currentDocName == null || currentDocName.isEmpty())
                ? "点墨文档"
                : currentDocName.replaceAll("\\.[^.]+$", "")) + ".docx";
        try {
            JSONObject opts = new JSONObject(optsJson);
            opts.put("inline", true);
            String customFile = opts.optString("fileName", "").trim();
            if (!customFile.isEmpty()) {
                fileName = customFile.toLowerCase(java.util.Locale.ROOT).endsWith(".docx")
                        ? customFile : (customFile + ".docx");
            }
            JSONObject res = new JSONObject(nativeApi("POST", "/api/export/docx", opts.toString()));
            if (res.has("error")) {
                notifyExportDone(false, "导出 Word 失败：" + res.optString("error"));
                return;
            }
            b64 = res.optString("docxBase64", "");
        } catch (Throwable t) {
            notifyExportDone(false, "生成 Word 失败：" + t.getMessage());
            return;
        }
        if (b64.isEmpty()) {
            notifyExportDone(false, "生成的 Word 内容为空");
            return;
        }
        final File outFile = new File(getCacheDir(), "export-out-" + System.currentTimeMillis() + ".docx");
        try {
            byte[] bytes = android.util.Base64.decode(b64, android.util.Base64.DEFAULT);
            try (FileOutputStream fos = new FileOutputStream(outFile)) {
                fos.write(bytes);
            }
        } catch (Throwable t) {
            outFile.delete();
            notifyExportDone(false, "写入 Word 临时文件失败：" + t.getMessage());
            return;
        }
        final String finalFileName = fileName;
        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (!alive()) { outFile.delete(); return; }
                if (pendingExportBinaryFile != null && !pendingExportBinaryFile.equals(outFile)) {
                    pendingExportBinaryFile.delete();
                }
                pendingExportBinaryFile = outFile;
                pendingExportBinaryLabel = "Word 文档";
                try {
                    Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
                    intent.addCategory(Intent.CATEGORY_OPENABLE);
                    intent.setType("application/vnd.openxmlformats-officedocument.wordprocessingml.document");
                    intent.putExtra(Intent.EXTRA_TITLE, finalFileName);
                    startActivityForResult(intent, REQ_EXPORT_BINARY);
                } catch (Throwable t) {
                    pendingExportBinaryFile = null;
                    outFile.delete();
                    notifyExportDone(false, "无法打开保存界面：" + t.getMessage());
                }
            }
        });
    }

    private void renderDirectPng(String optsJson) {
        String html = "";
        int widthPx = 540;
        boolean dark = false;
        String fileName = ((currentDocName == null || currentDocName.isEmpty())
                ? "点墨文档"
                : currentDocName.replaceAll("\\.[^.]+$", "")) + ".png";
        try {
            JSONObject opts = new JSONObject(optsJson);
            widthPx = Math.max(380, Math.min(820, opts.optInt("widthPx", 540)));
            dark = opts.optBoolean("dark", false);
            opts.put("widthPx", widthPx);
            String customFile = opts.optString("fileName", "").trim();
            if (!customFile.isEmpty()) {
                fileName = customFile.toLowerCase(java.util.Locale.ROOT).endsWith(".png")
                        ? customFile : (customFile + ".png");
            }
            JSONObject res = new JSONObject(nativeApi("POST", "/api/export/png-html", opts.toString()));
            html = res.optString("html", "");
        } catch (Throwable t) {
            notifyExportDone(false, "准备长图失败：" + t.getMessage());
            return;
        }
        if (html.isEmpty()) {
            notifyExportDone(false, "长图内容为空");
            return;
        }
        // IMPORTANT: WebView always lays out CSS pixels at the real display density.
        // Clamping density below displayMetrics.density makes the WebView narrower/shorter
        // than the CSS page and clips both the right and bottom edges.
        final float density = Math.max(1f, getResources().getDisplayMetrics().density);
        final int cssW = widthPx;
        final int viewW = Math.round(cssW * density);
        final int initH = Math.round(900 * density);
        final String finalHtml = html;
        final boolean finalDark = dark;
        final String finalFileName = fileName;

        runOnUiThread(new Runnable() {
            @Override public void run() {
                if (!alive() || webHost == null) {
                    notifyExportDone(false, "页面已关闭");
                    return;
                }
                try {
                    if (activeExportWebView != null) {
                        WebView prev = activeExportWebView;
                        activeExportWebView = null;
                        cleanupExportView(prev);
                    }
                    final WebView exportView = new WebView(MainActivity.this);
                    activeExportWebView = exportView;
                    exportView.setVisibility(View.INVISIBLE);
                    exportView.setBackgroundColor(finalDark ? 0xFF161A20 : 0xFFF4F5F7);
                    WebSettings es = exportView.getSettings();
                    es.setJavaScriptEnabled(true);
                    es.setAllowFileAccess(false);
                    es.setAllowContentAccess(false);
                    es.setTextZoom(100);
                    webHost.addView(exportView, 0, new FrameLayout.LayoutParams(viewW, initH));

                    exportView.setWebViewClient(new WebViewClient() {
                        private boolean handled = false;
                        @Override
                        public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
                            return interceptLocalAsset(request);
                        }
                        @Override
                        public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
                            if (request != null && request.isForMainFrame() && !handled) {
                                handled = true;
                                cleanupExportView(exportView);
                                notifyExportDone(false, "长图渲染加载失败");
                            }
                        }
                        @Override
                        public void onPageFinished(WebView view, String url) {
                            if (handled) return;
                            handled = true;
                            final long deadline = android.os.SystemClock.uptimeMillis() + 3500L;
                            final Runnable capture = new Runnable() {
                                @Override public void run() {
                                    if (!alive()) { cleanupExportView(exportView); return; }
                                    exportView.evaluateJavascript(
                                            "(function(){var r=document.body.getBoundingClientRect();"
                                                    + "return Math.max(300,Math.ceil(Math.max(r.height,document.documentElement.scrollHeight,document.body.scrollHeight)));})();",
                                            new ValueCallback<String>() {
                                                @Override public void onReceiveValue(String val) {
                                                    int cssH = 900;
                                                    try { cssH = Math.max(300, (int) Math.ceil(Double.parseDouble(val))); } catch (Throwable ignored) {}
                                                    drawWebViewToPng(exportView, viewW, cssH, density, finalDark, finalFileName);
                                                }
                                            });
                                }
                            };
                            final Runnable[] pollRef = new Runnable[1];
                            pollRef[0] = new Runnable() {
                                @Override public void run() {
                                    if (!alive()) { cleanupExportView(exportView); return; }
                                    String readyJs = "(function(){if(!window.__pdfReady)return '0';"
                                            + "if(document.fonts&&document.fonts.status==='loading')return '0';"
                                            + "var imgs=document.images;for(var i=0;i<imgs.length;i++){if(!imgs[i].complete)return '0';}"
                                            + "return '1';})();";
                                    exportView.evaluateJavascript(readyJs, new ValueCallback<String>() {
                                        @Override public void onReceiveValue(String res) {
                                            if ("\"1\"".equals(res) || "1".equals(res) || android.os.SystemClock.uptimeMillis() >= deadline) {
                                                exportView.postDelayed(capture, 80);
                                            } else {
                                                exportView.postDelayed(pollRef[0], 100);
                                            }
                                        }
                                    });
                                }
                            };
                            exportView.postDelayed(pollRef[0], 140);
                        }
                    });
                    exportView.loadDataWithBaseURL("https://mdrs.local/", finalHtml, "text/html", "utf-8", null);
                } catch (Throwable t) {
                    notifyExportDone(false, "渲染长图失败：" + t.getMessage());
                }
            }
        });
    }

    private void drawWebViewToPng(
            WebView exportView, int viewW, int totalCssH, float density, boolean dark, final String fileName) {
        try {
            int rawH = Math.max(200, Math.round((totalCssH + 4) * density));
            int maxPixels = 20 * 1024 * 1024;
            int maxDim = 16000;
            float scaleDown = 1f;
            long area = (long) viewW * (long) rawH;
            if (area > maxPixels) {
                scaleDown = Math.min(scaleDown, (float) Math.sqrt((double) maxPixels / (double) area));
            }
            if (rawH > maxDim) {
                scaleDown = Math.min(scaleDown, (float) maxDim / (float) rawH);
            }
            if (viewW > maxDim) {
                scaleDown = Math.min(scaleDown, (float) maxDim / (float) viewW);
            }
            int bmpW = Math.max(100, Math.round(viewW * scaleDown));
            int bmpH = Math.max(100, Math.round(rawH * scaleDown));

            int wSpec = View.MeasureSpec.makeMeasureSpec(viewW, View.MeasureSpec.EXACTLY);
            int hSpec = View.MeasureSpec.makeMeasureSpec(rawH, View.MeasureSpec.EXACTLY);
            exportView.measure(wSpec, hSpec);
            exportView.layout(0, 0, viewW, rawH);

            final android.graphics.Bitmap bmp = android.graphics.Bitmap.createBitmap(
                    bmpW, bmpH, android.graphics.Bitmap.Config.ARGB_8888);
            Canvas canvas = new Canvas(bmp);
            canvas.drawColor(dark ? 0xFF161A20 : 0xFFF4F5F7);
            if (scaleDown < 0.999f) {
                canvas.scale(scaleDown, scaleDown);
            }
            exportView.draw(canvas);
            cleanupExportView(exportView);

            new Thread(new Runnable() {
                @Override public void run() {
                    final File outFile = new File(getCacheDir(), "export-out-" + System.currentTimeMillis() + ".png");
                    try (FileOutputStream fos = new FileOutputStream(outFile)) {
                        if (!bmp.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, fos)) {
                            throw new java.io.IOException("PNG 编码失败");
                        }
                    } catch (final Throwable t) {
                        outFile.delete();
                        notifyExportDone(false, "写入长图失败：" + t.getMessage());
                        return;
                    } finally {
                        bmp.recycle();
                    }
                    runOnUiThread(new Runnable() {
                        @Override public void run() {
                            if (!alive()) { outFile.delete(); return; }
                            if (pendingExportBinaryFile != null && !pendingExportBinaryFile.equals(outFile)) {
                                pendingExportBinaryFile.delete();
                            }
                            pendingExportBinaryFile = outFile;
                            pendingExportBinaryLabel = "PNG 长图";
                            try {
                                Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
                                intent.addCategory(Intent.CATEGORY_OPENABLE);
                                intent.setType("image/png");
                                intent.putExtra(Intent.EXTRA_TITLE, fileName);
                                startActivityForResult(intent, REQ_EXPORT_BINARY);
                            } catch (Throwable t) {
                                pendingExportBinaryFile = null;
                                outFile.delete();
                                notifyExportDone(false, "无法打开保存界面：" + t.getMessage());
                            }
                        }
                    });
                }
            }, "mdrs-png-write").start();
        } catch (Throwable t) {
            cleanupExportView(exportView);
            notifyExportDone(false, "生成长图失败：" + t.getMessage());
        }
    }

}