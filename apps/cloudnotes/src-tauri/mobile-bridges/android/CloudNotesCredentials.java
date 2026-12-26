package app.cloudnotes.mobile.security;

import android.content.Context;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.AtomicFile;
import android.util.Base64;
import androidx.annotation.Keep;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.Arrays;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/** Private JNI entry point. No JavascriptInterface or Tauri command exposes it. */
@Keep
public final class CloudNotesCredentials {
    private static final String STORE = "AndroidKeyStore";
    private static final int IV_SIZE = 12;

    private CloudNotesCredentials() {}

    // Both the file and its non-exportable wrapping key are scoped to one account.
    // Deleting a device secret also revokes the corresponding wrapping key.
    public static synchronized byte[] access(Context context, String operation,
            String namespace, String account, byte[] value) throws Exception {
        try {
            byte[] id = (namespace + "\0" + account).getBytes(StandardCharsets.UTF_8);
            String alias = "cn-v1-" + Base64.encodeToString(id,
                    Base64.URL_SAFE | Base64.NO_WRAP | Base64.NO_PADDING);
            AtomicFile record = new AtomicFile(new File(context.getNoBackupFilesDir(), alias));
            KeyStore store = KeyStore.getInstance(STORE);
            store.load(null);
            if ("delete".equals(operation)) {
                store.deleteEntry(alias);
                record.delete();
                return null;
            }
            SecretKey key = (SecretKey) store.getKey(alias, null);
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            if ("get".equals(operation)) {
                if (key == null) return null;
                byte[] bytes = record.readFully();
                if (bytes.length < IV_SIZE + 16) throw new IOException("Invalid credential");
                cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(128, bytes, 0, IV_SIZE));
                cipher.updateAAD(id);
                return cipher.doFinal(bytes, IV_SIZE, bytes.length - IV_SIZE);
            }
            if (!"set".equals(operation)) throw new IllegalArgumentException("Invalid operation");
            if (key == null) {
                KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE);
                generator.init(new KeyGenParameterSpec.Builder(alias,
                        KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                        .setKeySize(256)
                        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                        .build());
                key = generator.generateKey();
            }
            cipher.init(Cipher.ENCRYPT_MODE, key);
            cipher.updateAAD(id);
            byte[] iv = cipher.getIV();
            if (iv.length != IV_SIZE) throw new IOException("Unexpected IV size");
            byte[] encrypted = cipher.doFinal(value);
            FileOutputStream stream = record.startWrite();
            try {
                stream.write(iv);
                stream.write(encrypted);
                record.finishWrite(stream);
            } catch (IOException error) {
                record.failWrite(stream);
                throw error;
            }
            return null;
        } finally {
            Arrays.fill(value, (byte) 0);
        }
    }
}
