package app.panocraft.essai;

import android.app.Activity;
import android.app.ActivityManager;
import android.content.ClipData;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.PowerManager;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import android.system.Os;
import android.view.View;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.RadioButton;
import android.widget.RadioGroup;
import android.widget.ScrollView;
import android.widget.TextView;

import java.io.BufferedReader;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.FileReader;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

/**
 * Trial of the PanoCraft engine on a phone: chooses files, runs the same
 * command-line tool as the tests of the Windows version, shows the panorama and
 * tells how long each step took and how much memory was used.
 */
public class MainActivity extends Activity {
    private static final int PHOTOS = 1, VIDEO = 2;
    /** "[  12.3s]  42%  match     Recherche des repères… 3 / 12 images" */
    private static final Pattern LINE = Pattern.compile("\\[\\s*([\\d.]+)s\\]\\s+([\\d.]+)%\\s+(\\S+)\\s+(.*)");

    private Button photos, video, start, save, share;
    private RadioGroup size, fill;
    private TextView chosen, now, report;
    private ProgressBar bar;
    private ImageView view;
    private final List<File> inputs = new ArrayList<>();
    private Process process;
    private volatile boolean cancelled;
    private File output;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        LinearLayout page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        int m = dp(20);
        page.setPadding(m, m, m, m);
        page.addView(text("Essai du moteur sur téléphone. Laissez l'application ouverte pendant le calcul.", 14, false));

        photos = button("Choisir des photos (JPEG, PNG)", v -> pick(PHOTOS));
        video = button("Choisir une vidéo", v -> pick(VIDEO));
        page.addView(photos);
        page.addView(video);
        chosen = text("Rien de choisi", 14, false);
        page.addView(chosen);

        page.addView(text("Taille du panorama", 14, true));
        size = choices("100 %", "50 %", "25 %");
        size.check(size.getChildAt(1).getId());
        page.addView(size);
        page.addView(text("Zones vides", 14, true));
        fill = choices("Coupées", "Remplies (rapide)", "Remplies (IA)");
        page.addView(fill);

        start = button("Assembler", v -> toggle());
        start.setEnabled(false);
        page.addView(start);
        bar = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        bar.setMax(100);
        page.addView(bar);
        now = text("", 14, false);
        page.addView(now);

        view = new ImageView(this);
        view.setAdjustViewBounds(true);
        page.addView(view);
        save = button("Enregistrer dans la galerie", v -> save());
        share = button("Partager le compte rendu", v -> shareReport());
        save.setVisibility(View.GONE);
        share.setVisibility(View.GONE);
        page.addView(save);
        page.addView(share);
        report = text("", 12, false);
        report.setTypeface(Typeface.MONOSPACE);
        report.setTextIsSelectable(true);
        page.addView(report);

        ScrollView scroll = new ScrollView(this);
        scroll.setFitsSystemWindows(true);
        scroll.addView(page);
        setContentView(scroll);

        // automatic test (adb shell am start … --es essai <folder> --ei taille 0 --ei vide 1):
        // files put by adb in the application's own folder
        String test = getIntent().getStringExtra("essai");
        File[] in = test == null ? null : new File(getExternalFilesDir(null), test).listFiles();
        if (in != null) {
            Arrays.sort(in);
            inputs.addAll(Arrays.asList(in));
            chosen.setText(test + " : " + in.length + " fichier(s)");
            size.check(size.getChildAt(getIntent().getIntExtra("taille", 0)).getId());
            fill.check(fill.getChildAt(getIntent().getIntExtra("vide", 0)).getId());
            toggle();
        }
    }

    // --- choosing files ---------------------------------------------------------

    private void pick(int what) {
        Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE);
        if (what == PHOTOS) {
            i.setType("image/*").putExtra(Intent.EXTRA_MIME_TYPES, new String[] {"image/jpeg", "image/png", "image/tiff"}).putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
        } else {
            i.setType("video/*");
        }
        startActivityForResult(i, what);
    }

    @Override
    protected void onActivityResult(int what, int result, Intent data) {
        if (result != RESULT_OK || data == null) return;
        List<Uri> uris = new ArrayList<>();
        ClipData many = data.getClipData();
        if (many != null) for (int k = 0; k < many.getItemCount(); k++) uris.add(many.getItemAt(k).getUri());
        else if (data.getData() != null) uris.add(data.getData());
        enable(false);
        now.setText("Copie des fichiers…");
        new Thread(() -> {
            String told;
            try {
                // the engine reads files, not what other applications lend
                File dir = new File(getCacheDir(), "entree");
                empty(dir);
                dir.mkdirs();
                List<File> got = new ArrayList<>();
                long bytes = 0;
                for (Uri u : uris) {
                    File f = new File(dir, String.format(Locale.ROOT, "%03d_%s", got.size(), name(u)));
                    try (InputStream in = getContentResolver().openInputStream(u); OutputStream out = new FileOutputStream(f)) {
                        copy(in, out);
                    }
                    bytes += f.length();
                    got.add(f);
                }
                inputs.clear();
                inputs.addAll(got);
                told = (what == VIDEO ? "Vidéo : " + got.get(0).getName().substring(4) : got.size() + " photos") + " (" + bytes / 1000000 + " Mo)";
            } catch (Exception e) {
                inputs.clear();
                told = "Fichiers illisibles : " + e;
            }
            String t = told;
            runOnUiThread(() -> {
                chosen.setText(t);
                now.setText("");
                enable(true);
            });
        }).start();
    }

    private String name(Uri u) {
        String n = "image";
        try (Cursor c = getContentResolver().query(u, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst() && c.getString(0) != null) n = c.getString(0);
        }
        return n.replaceAll("[^A-Za-z0-9._-]", "_");
    }

    // --- running the engine -------------------------------------------------------

    /** The layout the engine expects, made of links to the unpacked programs. */
    private File engine() throws Exception {
        File libs = new File(getApplicationInfo().nativeLibraryDir);
        File root = new File(getFilesDir(), "engine");
        empty(root);
        File hugin = new File(root, "hugin/bin"), ffmpeg = new File(root, "ffmpeg/bin"), data = new File(root, "data");
        hugin.mkdirs();
        ffmpeg.mkdirs();
        data.mkdirs();
        for (String t : new String[] {"pto_gen", "cpfind", "cpclean", "linefind", "autooptimiser", "pano_modify", "nona", "enblend", "verdandi"})
            Os.symlink(new File(libs, "lib" + t + ".so").getPath(), new File(hugin, t).getPath());
        Os.symlink(new File(libs, "libffmpeg.so").getPath(), new File(ffmpeg, "ffmpeg").getPath());
        try (InputStream in = getAssets().open("celeste.model"); OutputStream out = new FileOutputStream(new File(data, "celeste.model"))) {
            copy(in, out);
        }
        return root;
    }

    private void toggle() {
        if (process != null) {
            cancelled = true;
            process.destroy();
            return;
        }
        int s = size.indexOfChild(findViewById(size.getCheckedRadioButtonId()));
        int f = fill.indexOfChild(findViewById(fill.getCheckedRadioButtonId()));
        String scale = new String[] {"1", "0.5", "0.25"}[s];
        String filling = new String[] {"none", "fast", "ai"}[f];
        cancelled = false;
        enable(false);
        start.setEnabled(true);
        start.setText("Annuler");
        save.setVisibility(View.GONE);
        share.setVisibility(View.GONE);
        view.setImageDrawable(null);
        report.setText("");
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        new Thread(() -> run(scale, filling)).start();
    }

    private void run(String scale, String filling) {
        PowerManager.WakeLock awake = ((PowerManager) getSystemService(Context.POWER_SERVICE)).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "PanoCraft:essai");
        awake.acquire(3 * 3600 * 1000L);
        Map<String, Float> steps = new LinkedHashMap<>();
        StringBuilder last = new StringBuilder();
        long t0 = System.nanoTime();
        Peak peak = new Peak();
        int code = -1;
        String failure = null;
        try {
            File work = new File(getCacheDir(), "travail");
            empty(work);
            work.mkdirs();
            output = new File(getCacheDir(), "panorama.jpg");
            output.delete();
            File libs = new File(getApplicationInfo().nativeLibraryDir), root = engine();
            List<String> cmd = new ArrayList<>();
            cmd.add(new File(libs, "libpanocraft.so").getPath());
            cmd.add("stitch");
            for (File i : inputs) cmd.add(i.getPath());
            cmd.addAll(List.of("-o", output.getPath(), "--scale", scale, "--fill", filling, "--crop", filling.equals("none") ? "auto" : "all", "--verbose"));
            ProcessBuilder b = new ProcessBuilder(cmd).directory(work).redirectErrorStream(true);
            Map<String, String> env = b.environment();
            env.put("PANOCRAFT_ENGINE", root.getPath());
            env.put("PANOCRAFT_WORK", work.getPath());
            env.put("HUGIN_DATA", new File(root, "data").getPath());
            env.put("ORT_DYLIB_PATH", new File(libs, "libonnxruntime.so").getPath());
            env.put("HOME", getFilesDir().getPath());
            env.put("TMPDIR", work.getPath());
            process = b.start();
            peak.start();
            String step = null;
            float since = 0;
            try (BufferedReader r = new BufferedReader(new InputStreamReader(process.getInputStream()))) {
                for (String l; (l = r.readLine()) != null; ) {
                    Matcher m = LINE.matcher(l);
                    if (!m.matches()) {
                        last.append(l).append('\n');
                        if (last.length() > 3000) last.delete(0, last.length() - 3000);
                        continue;
                    }
                    float t = Float.parseFloat(m.group(1));
                    if (!m.group(3).equals(step)) {
                        if (step != null) steps.merge(step, t - since, Float::sum);
                        step = m.group(3);
                        since = t;
                    }
                    int pct = Math.round(Float.parseFloat(m.group(2)));
                    String what = m.group(4).trim();
                    runOnUiThread(() -> {
                        bar.setProgress(pct);
                        now.setText(pct + " % · " + what);
                    });
                }
            }
            code = process.waitFor();
            if (step != null) steps.merge(step, (System.nanoTime() - t0) / 1e9f - since, Float::sum);
        } catch (Exception e) {
            failure = e.toString();
        }
        peak.done = true;
        process = null;
        awake.release();
        float total = (System.nanoTime() - t0) / 1e9f;
        boolean good = code == 0 && output.isFile();
        Bitmap small = good ? preview(output) : null;
        String told = describe(good, code, failure, total, steps, peak, scale, filling, last.toString());
        runOnUiThread(() -> {
            getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            start.setText("Assembler");
            enable(true);
            bar.setProgress(good ? 100 : 0);
            now.setText(good ? "Terminé en " + clock(total) : cancelled ? "Annulé" : "Échec, voir le compte rendu");
            view.setImageBitmap(small);
            report.setText(told);
            save.setVisibility(good ? View.VISIBLE : View.GONE);
            share.setVisibility(View.VISIBLE);
        });
        if (getIntent().hasExtra("essai")) keepForTest(told, good);
    }

    private void keepForTest(String told, boolean good) {
        File dir = getExternalFilesDir(null);
        try {
            if (good) try (InputStream in = new FileInputStream(output); OutputStream out = new FileOutputStream(new File(dir, "panorama.jpg"))) {
                copy(in, out);
            }
            try (OutputStream out = new FileOutputStream(new File(dir, "compte-rendu.txt"))) {
                out.write(told.getBytes("UTF-8"));
            }
        } catch (Exception e) {
            android.util.Log.e("PanoCraft", "test", e);
        }
    }

    private String describe(boolean good, int code, String failure, float total, Map<String, Float> steps, Peak peak, String scale, String filling, String last) {
        ActivityManager.MemoryInfo mem = new ActivityManager.MemoryInfo();
        ((ActivityManager) getSystemService(ACTIVITY_SERVICE)).getMemoryInfo(mem);
        StringBuilder s = new StringBuilder("PanoCraft essai 1\n");
        s.append(Build.MANUFACTURER).append(' ').append(Build.MODEL).append(" · Android ").append(Build.VERSION.RELEASE).append('\n');
        s.append(String.format(Locale.FRANCE, "%d cœurs · %.1f Go de mémoire%n", Runtime.getRuntime().availableProcessors(), mem.totalMem / 1e9));
        s.append(chosen.getText()).append("\nTaille ").append(scale).append(" · remplissage ").append(filling).append('\n');
        s.append(good ? "Réussi" : cancelled ? "Annulé" : "ÉCHEC (code " + code + ")").append(" en ").append(clock(total)).append('\n');
        s.append(String.format(Locale.FRANCE, "Mémoire au plus : %.2f Go (%s)%n", peak.kb / 1e6, peak.who));
        if (good) {
            BitmapFactory.Options o = new BitmapFactory.Options();
            o.inJustDecodeBounds = true;
            BitmapFactory.decodeFile(output.getPath(), o);
            s.append("Panorama : ").append(o.outWidth).append(" × ").append(o.outHeight).append(" px\n");
        }
        for (Map.Entry<String, Float> e : steps.entrySet()) s.append(String.format(Locale.FRANCE, "  %-9s %7.1f s%n", e.getKey(), e.getValue()));
        if (failure != null) s.append(failure).append('\n');
        if (!good && !cancelled || !last.isEmpty()) s.append('\n').append(last);
        return s.toString();
    }

    /** Memory of the engine's programs, all together, looked at twice a second. */
    private static class Peak extends Thread {
        volatile boolean done;
        long kb;
        String who = "";

        @Override
        public void run() {
            int me = android.os.Process.myPid();
            while (!done) {
                long sum = 0;
                StringBuilder names = new StringBuilder();
                File[] all = new File("/proc").listFiles((d, n) -> n.matches("\\d+"));
                if (all != null) for (File p : all) {
                    if (Integer.parseInt(p.getName()) == me) continue;
                    try (BufferedReader r = new BufferedReader(new FileReader(new File(p, "status")))) {
                        String name = "";
                        for (String l; (l = r.readLine()) != null; ) {
                            if (l.startsWith("Name:")) name = l.substring(5).trim();
                            if (l.startsWith("VmRSS:")) {
                                sum += Long.parseLong(l.replaceAll("\\D", ""));
                                names.append(names.length() > 0 ? ", " : "").append(name.replaceAll("^lib|\\.so$", ""));
                            }
                        }
                    } catch (Exception e) {
                        // it ended meanwhile
                    }
                }
                if (sum > kb) {
                    kb = sum;
                    who = names.toString();
                }
                try {
                    sleep(500);
                } catch (InterruptedException e) {
                    return;
                }
            }
        }
    }

    // --- result ---------------------------------------------------------------------

    private Bitmap preview(File f) {
        BitmapFactory.Options o = new BitmapFactory.Options();
        o.inJustDecodeBounds = true;
        BitmapFactory.decodeFile(f.getPath(), o);
        o.inSampleSize = 1;
        while (o.outWidth / o.inSampleSize > 3000) o.inSampleSize *= 2;
        o.inJustDecodeBounds = false;
        return BitmapFactory.decodeFile(f.getPath(), o);
    }

    private void save() {
        ContentValues v = new ContentValues();
        v.put(MediaStore.Images.Media.DISPLAY_NAME, "PanoCraft_" + System.currentTimeMillis() / 1000 + ".jpg");
        v.put(MediaStore.Images.Media.MIME_TYPE, "image/jpeg");
        v.put(MediaStore.Images.Media.RELATIVE_PATH, "Pictures/PanoCraft");
        ContentResolver r = getContentResolver();
        try {
            Uri u = r.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, v);
            try (InputStream in = new FileInputStream(output); OutputStream out = r.openOutputStream(u)) {
                copy(in, out);
            }
            now.setText("Enregistré dans Images › PanoCraft");
            save.setVisibility(View.GONE);
        } catch (Exception e) {
            now.setText("Enregistrement impossible : " + e);
        }
    }

    private void shareReport() {
        startActivity(Intent.createChooser(new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, report.getText().toString()), "Compte rendu"));
    }

    // --- small things -----------------------------------------------------------------

    private void enable(boolean on) {
        photos.setEnabled(on);
        video.setEnabled(on);
        start.setEnabled(on && !inputs.isEmpty());
    }

    private static String clock(float s) {
        return s < 60 ? String.format(Locale.FRANCE, "%.0f s", s) : String.format(Locale.FRANCE, "%d min %02d s", (int) s / 60, (int) s % 60);
    }

    private int dp(int v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }

    private TextView text(String s, int sp, boolean title) {
        TextView t = new TextView(this);
        t.setText(s);
        t.setTextSize(sp);
        if (title) t.setTypeface(Typeface.DEFAULT_BOLD);
        t.setPadding(0, dp(title ? 14 : 6), 0, dp(4));
        return t;
    }

    private Button button(String s, View.OnClickListener l) {
        Button b = new Button(this);
        b.setText(s);
        b.setAllCaps(false);
        b.setOnClickListener(l);
        return b;
    }

    private RadioGroup choices(String... names) {
        RadioGroup g = new RadioGroup(this);
        for (String n : names) {
            RadioButton b = new RadioButton(this);
            b.setId(View.generateViewId());
            b.setText(n);
            g.addView(b);
        }
        g.check(g.getChildAt(0).getId());
        return g;
    }

    private static void copy(InputStream in, OutputStream out) throws Exception {
        byte[] b = new byte[1 << 16];
        for (int n; (n = in.read(b)) > 0; ) out.write(b, 0, n);
    }

    /** Removes what the application itself put in a folder of its own. */
    private static void empty(File f) {
        File[] in = java.nio.file.Files.isSymbolicLink(f.toPath()) ? null : f.listFiles();
        if (in != null) for (File c : in) empty(c);
        f.delete();
    }
}
