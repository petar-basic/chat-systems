package com.chatsystems.push

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.json.JSONArray
import org.json.JSONObject

class PushKey(
    val keyId: String,
    val server: String,
    val privateKey: ByteArray,
    val publicKey: String,
    val auth: String,
)

class PushKeys(context: Context) {
    private val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private fun wrapping(): SecretKey {
        val store = KeyStore.getInstance(KEYSTORE).apply { load(null) }
        (store.getKey(WRAP, null) as? SecretKey)?.let { return it }
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE).run {
            init(
                KeyGenParameterSpec.Builder(WRAP, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .build()
            )
            generateKey()
        }
    }

    private fun wrap(bytes: ByteArray): String {
        val cipher = Cipher.getInstance(CIPHER).apply { init(Cipher.ENCRYPT_MODE, wrapping()) }
        return PushCrypto.encode(cipher.iv + cipher.doFinal(bytes))
    }

    private fun unwrap(text: String): ByteArray {
        val raw = PushCrypto.decode(text)
        val cipher = Cipher.getInstance(CIPHER).apply {
            init(Cipher.DECRYPT_MODE, wrapping(), GCMParameterSpec(128, raw.copyOfRange(0, 12)))
        }
        return cipher.doFinal(raw, 12, raw.size - 12)
    }

    fun all(): List<PushKey> = try {
        val array = JSONArray(prefs.getString(ENTRY, "[]"))
        (0 until array.length()).map { index ->
            val entry = array.getJSONObject(index)
            PushKey(
                keyId = entry.getString("keyId"),
                server = entry.getString("server"),
                privateKey = unwrap(entry.getString("privateKey")),
                publicKey = entry.getString("publicKey"),
                auth = entry.getString("auth"),
            )
        }
    } catch (error: Exception) {
        emptyList()
    }

    private fun save(keys: List<PushKey>) {
        val array = JSONArray()
        keys.forEach { key ->
            array.put(
                JSONObject()
                    .put("keyId", key.keyId)
                    .put("server", key.server)
                    .put("privateKey", wrap(key.privateKey))
                    .put("publicKey", key.publicKey)
                    .put("auth", key.auth)
            )
        }
        prefs.edit().putString(ENTRY, array.toString()).apply()
    }

    fun byId(keyId: String): PushKey? = all().firstOrNull { it.keyId == keyId }

    fun forServer(server: String): PushKey {
        val keys = all()
        keys.firstOrNull { it.server == server }?.let { return it }
        return PushCrypto.newKey(server).also { save(keys + it) }
    }

    fun forget(server: String) {
        save(all().filter { it.server != server })
    }

    companion object {
        private const val PREFS = "chat_push"
        private const val ENTRY = "keys"
        private const val WRAP = "chat_push_keys"
        private const val KEYSTORE = "AndroidKeyStore"
        private const val CIPHER = "AES/GCM/NoPadding"
    }
}
