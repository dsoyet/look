package com.dsoyet.look;

import android.app.Activity;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import java.io.File;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;
import java.security.KeyPairGenerator;
import java.security.KeyStore;
import java.security.spec.MGF1ParameterSpec;
import javax.crypto.Cipher;
import javax.crypto.spec.OAEPParameterSpec;
import javax.crypto.spec.PSource;

/** The ADB staging area only contains a public key and sealed bytes. */
public final class SourceConfig {
    private static final String KEY = "look-smb";
    public static boolean diagnosing(Activity app) {
        return app.getIntent().getBooleanExtra("smbDiagnose", false);
    }

    public static byte[] load(Activity app) throws Exception {
        File config = new File(app.getNoBackupFilesDir(), KEY);
        boolean export = app.getIntent().getBooleanExtra("smbKey", false);
        boolean forget = app.getIntent().getBooleanExtra("smbForget", false);
        File cache = app.getExternalCacheDir();
        File pending = new File(cache, KEY + ".bin");
        boolean probe = diagnosing(app);
        if (probe) {
            android.util.Log.i("LookXR", "SMB_CHECK config stored=" + config.isFile()
                    + " pending=" + pending.isFile());
            if (!config.isFile()) return null;
        }
        if (!export && !forget && !config.exists() && !pending.exists()) return null;
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        if (!probe && forget) {
            Files.deleteIfExists(config.toPath());
            Files.deleteIfExists(pending.toPath());
            store.deleteEntry(KEY);
            return null;
        }
        if (!probe && export) {
            if (!store.containsAlias(KEY)) {
                KeyPairGenerator generator = KeyPairGenerator.getInstance("RSA", "AndroidKeyStore");
                generator.initialize(new KeyGenParameterSpec.Builder(KEY, KeyProperties.PURPOSE_DECRYPT)
                        .setKeySize(3072)
                        .setDigests(KeyProperties.DIGEST_SHA256, KeyProperties.DIGEST_SHA1)
                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_RSA_OAEP).build());
                generator.generateKeyPair();
            }
            Files.write(new File(cache, KEY + ".der").toPath(),
                    store.getCertificate(KEY).getPublicKey().getEncoded());
            return null;
        }
        boolean importing = !probe && pending.isFile();
        File input = importing ? pending : config;
        if (input.length() != 384) throw new IllegalArgumentException();
        byte[] sealed = Files.readAllBytes(input.toPath());
        Cipher cipher = Cipher.getInstance("RSA/ECB/OAEPPadding");
        cipher.init(Cipher.DECRYPT_MODE, store.getKey(KEY, null),
                new OAEPParameterSpec("SHA-256", "MGF1", MGF1ParameterSpec.SHA1, PSource.PSpecified.DEFAULT));
        byte[] bytes = cipher.doFinal(sealed);
        if (importing) {
            File temp = new File(app.getNoBackupFilesDir(), KEY + ".tmp");
            Files.write(temp.toPath(), sealed);
            Files.move(temp.toPath(), config.toPath(), StandardCopyOption.ATOMIC_MOVE);
            Files.delete(pending.toPath());
        }
        return bytes;
    }
}
