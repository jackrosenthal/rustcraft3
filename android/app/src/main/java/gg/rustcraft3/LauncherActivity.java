package gg.rustcraft3;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Environment;
import android.provider.DocumentsContract;
import android.provider.Settings;
import android.util.Log;
import android.view.Gravity;
import android.view.View;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

import java.io.File;
import java.io.FileOutputStream;
import java.io.OutputStream;
import java.io.FileInputStream;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

/**
 * Starts the game once it can: the app may read shared storage (All files access, asked
 * once), and the player's Warcraft III folder (the one holding war3.mpq) is found. The
 * folder and the extra map folders go to the game in files/datadir.txt and files/maps.txt.
 * Crash notes the game left in files/crash are written to the log.
 */
public class LauncherActivity extends Activity {
    private static final String TAG = "war3";
    private static final int PICK = 1;
    private TextView text;
    private Button button;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setGravity(Gravity.CENTER);
        box.setPadding(64, 64, 64, 64);
        box.setBackgroundColor(0xff101410);
        text = new TextView(this);
        text.setTextColor(0xffe8d9a0);
        text.setTextSize(18);
        text.setGravity(Gravity.CENTER);
        button = new Button(this);
        box.addView(text);
        box.addView(button);
        setContentView(box);
        logCrashNotes();
    }

    @Override
    protected void onResume() {
        super.onResume();
        next();
    }

    private void next() {
        if (!canRead()) {
            show("rustcraft3 reads your own Warcraft III game files where they are (for example Download/Warcraft III). "
                + "Allow it to read the files on this device, then come back.", "Allow file access", v -> askAccess());
            return;
        }
        File data = findData();
        if (data == null) {
            show("Your Warcraft III folder was not found. Copy it to this device (for example to "
                + "Download/Warcraft III), or pick the folder that holds war3.mpq.", "Pick the folder", v -> pick());
            return;
        }
        write("datadir.txt", data.getAbsolutePath());
        write("maps.txt", String.join("\n", extraMaps()));
        Intent i = new Intent(this, GameActivity.class);
        i.addFlags(Intent.FLAG_ACTIVITY_NO_ANIMATION);
        startActivity(i);
        finish();
    }

    private void show(String msg, String label, View.OnClickListener click) {
        text.setText(msg);
        button.setText(label);
        button.setOnClickListener(click);
    }

    private boolean canRead() {
        if (Build.VERSION.SDK_INT >= 30) return Environment.isExternalStorageManager();
        return checkSelfPermission(android.Manifest.permission.READ_EXTERNAL_STORAGE) == android.content.pm.PackageManager.PERMISSION_GRANTED;
    }

    private void askAccess() {
        if (Build.VERSION.SDK_INT >= 30) {
            try {
                startActivity(new Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:" + getPackageName())));
            } catch (Exception e) {
                startActivity(new Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION));
            }
        } else {
            requestPermissions(new String[] {android.Manifest.permission.READ_EXTERNAL_STORAGE, android.Manifest.permission.WRITE_EXTERNAL_STORAGE}, 2);
        }
    }

    private void pick() {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
        startActivityForResult(i, PICK);
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != PICK || result != RESULT_OK || data == null || data.getData() == null) return;
        // A folder on the device's own storage: "primary:Download/x" is /storage/emulated/0/Download/x.
        String id = DocumentsContract.getTreeDocumentId(data.getData());
        int colon = id.indexOf(':');
        if (colon < 0) return;
        String vol = id.substring(0, colon), rel = id.substring(colon + 1);
        File root = vol.equals("primary") ? Environment.getExternalStorageDirectory() : new File("/storage/" + vol);
        File dir = new File(root, rel);
        File found = hasGame(dir) ? dir : search(dir, 2);
        if (found != null) write("picked.txt", found.getAbsolutePath());
    }

    /** The game's folder: the one picked last, else the first with war3.mpq in the usual places. */
    private File findData() {
        String picked = read("picked.txt").trim();
        if (!picked.isEmpty() && hasGame(new File(picked))) return new File(picked);
        File ext = Environment.getExternalStorageDirectory();
        List<File> places = new ArrayList<>();
        String hint = BuildConfig.DATA_HINT;
        if (!hint.isEmpty()) places.add(new File(ext, hint));
        places.add(new File(ext, "Warcraft III"));
        places.add(new File(ext, "Download/Warcraft III"));
        places.add(new File(ext, "Download"));
        for (File p : places) {
            if (hasGame(p)) return p;
            File f = search(p, 2);
            if (f != null) return f;
        }
        return null;
    }

    private static File search(File dir, int depth) {
        File[] kids = dir.listFiles();
        if (kids == null || depth == 0) return null;
        for (File k : kids) if (k.isDirectory() && hasGame(k)) return k;
        for (File k : kids) {
            if (!k.isDirectory()) continue;
            File f = search(k, depth - 1);
            if (f != null) return f;
        }
        return null;
    }

    private static boolean hasGame(File dir) {
        String[] names = dir.list();
        if (names == null) return false;
        for (String n : names) if (n.equalsIgnoreCase("war3.mpq")) return true;
        return false;
    }

    /** The map collection the app carries (assets/maps), unpacked once per version into files/maps. */
    private List<String> extraMaps() {
        List<String> out = new ArrayList<>();
        try {
            String[] top = getAssets().list("maps");
            if (top == null || top.length == 0) return out;
            File dir = new File(getFilesDir(), "maps");
            File stamp = new File(dir, ".version");
            String version = String.valueOf(getPackageManager().getPackageInfo(getPackageName(), 0).getLongVersionCode());
            if (!stamp.exists() || !readFile(stamp).equals(version)) {
                deleteTree(dir);
                copyAssets("maps", dir);
                writeFile(stamp, version);
            }
            out.add(dir.getAbsolutePath());
        } catch (Exception e) {
            Log.w(TAG, "maps: " + e);
        }
        return out;
    }

    private void copyAssets(String from, File to) throws Exception {
        String[] kids = getAssets().list(from);
        if (kids != null && kids.length > 0) {
            to.mkdirs();
            for (String k : kids) copyAssets(from + "/" + k, new File(to, k));
            return;
        }
        try (InputStream in = getAssets().open(from); OutputStream out = new FileOutputStream(to)) {
            byte[] buf = new byte[1 << 16];
            int n;
            while ((n = in.read(buf)) > 0) out.write(buf, 0, n);
        }
    }

    private static void deleteTree(File f) {
        File[] kids = f.listFiles();
        if (kids != null) for (File k : kids) deleteTree(k);
        f.delete();
    }

    /** Crash notes from the game (files/crash/*.txt), written to the log and removed. */
    private void logCrashNotes() {
        File[] notes = new File(getFilesDir(), "crash").listFiles();
        if (notes == null) return;
        for (File f : notes) {
            Log.e(TAG, "crash note " + f.getName() + ":\n" + readFile(f));
            f.delete();
        }
    }

    private String read(String name) {
        return readFile(new File(getFilesDir(), name));
    }

    private void write(String name, String s) {
        writeFile(new File(getFilesDir(), name), s);
    }

    private static String readFile(File f) {
        try (InputStream in = new FileInputStream(f)) {
            ByteArrayOutputStream o = new ByteArrayOutputStream();
            byte[] buf = new byte[8192];
            int n;
            while ((n = in.read(buf)) > 0) o.write(buf, 0, n);
            return o.toString("UTF-8");
        } catch (Exception e) {
            return "";
        }
    }

    private static void writeFile(File f, String s) {
        try (OutputStream o = new FileOutputStream(f)) {
            o.write(s.getBytes(StandardCharsets.UTF_8));
        } catch (Exception e) {
            Log.w(TAG, "write " + f + ": " + e);
        }
    }
}
