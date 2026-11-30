package rs.mdrs.app;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;

import java.io.File;
import java.io.FileNotFoundException;

/**
 * Serves the downloaded update APK to the system installer.
 *
 * The framework has no FileProvider (that lives in AndroidX), and file:// URIs
 * are rejected by the installer since targetSdk 24, so a minimal provider over
 * the app cache is the dependency-free way to hand over a content:// URI.
 */
public class UpdateProvider extends ContentProvider {
    public static final String AUTHORITY = "rs.mdrs.app.updates";

    @Override
    public boolean onCreate() {
        return true;
    }

    @Override
    public Cursor query(Uri uri, String[] projection, String selection, String[] selectionArgs, String sortOrder) {
        return null;
    }

    @Override
    public String getType(Uri uri) {
        return "application/vnd.android.package-archive";
    }

    @Override
    public Uri insert(Uri uri, ContentValues values) {
        return null;
    }

    @Override
    public int delete(Uri uri, String selection, String[] selectionArgs) {
        return 0;
    }

    @Override
    public int update(Uri uri, ContentValues values, String selection, String[] selectionArgs) {
        return 0;
    }

    @Override
    public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
        String name = uri.getLastPathSegment();
        if (name == null || name.contains("/") || name.contains("..")) {
            throw new FileNotFoundException("bad update name");
        }
        File apk = new File(getContext().getCacheDir(), "updates/" + name);
        if (!apk.exists()) throw new FileNotFoundException(apk.getAbsolutePath());
        return ParcelFileDescriptor.open(apk, ParcelFileDescriptor.MODE_READ_ONLY);
    }
}
