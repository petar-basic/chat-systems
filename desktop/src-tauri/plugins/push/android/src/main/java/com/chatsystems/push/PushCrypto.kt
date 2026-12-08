package com.chatsystems.push

import android.util.Base64
import java.math.BigInteger
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.PublicKey
import java.security.SecureRandom
import java.security.interfaces.ECPrivateKey
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.ECParameterSpec
import java.security.spec.ECPoint
import java.security.spec.ECPublicKeySpec
import java.security.spec.PKCS8EncodedKeySpec
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import org.json.JSONObject

object PushCrypto {
    private const val FLAGS = Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP

    fun encode(bytes: ByteArray): String = Base64.encodeToString(bytes, FLAGS)

    fun decode(text: String): ByteArray = Base64.decode(text, FLAGS)

    private fun random(count: Int) = ByteArray(count).also { SecureRandom().nextBytes(it) }

    fun newKey(server: String): PushKey {
        val pair = KeyPairGenerator.getInstance("EC")
            .apply { initialize(ECGenParameterSpec("secp256r1")) }
            .generateKeyPair()
        val public = pair.public as ECPublicKey
        return PushKey(
            keyId = encode(random(12)),
            server = server,
            privateKey = pair.private.encoded,
            publicKey = encode(byteArrayOf(4) + fixed(public.w.affineX) + fixed(public.w.affineY)),
            auth = encode(random(16)),
        )
    }

    private fun fixed(n: BigInteger): ByteArray {
        val raw = n.toByteArray()
        return when {
            raw.size == 32 -> raw
            raw.size > 32 -> raw.copyOfRange(raw.size - 32, raw.size)
            else -> ByteArray(32 - raw.size) + raw
        }
    }

    private fun publicKey(point: ByteArray, params: ECParameterSpec): PublicKey {
        val x = BigInteger(1, point.copyOfRange(1, 33))
        val y = BigInteger(1, point.copyOfRange(33, 65))
        return KeyFactory.getInstance("EC").generatePublic(ECPublicKeySpec(ECPoint(x, y), params))
    }

    private fun hmac(key: ByteArray, data: ByteArray): ByteArray =
        Mac.getInstance("HmacSHA256").run {
            init(SecretKeySpec(key, "HmacSHA256"))
            doFinal(data)
        }

    private fun hkdf(salt: ByteArray, ikm: ByteArray, info: ByteArray, length: Int): ByteArray =
        hmac(hmac(salt, ikm), info + byteArrayOf(1)).copyOfRange(0, length)

    private fun label(text: String) = text.toByteArray(Charsets.US_ASCII) + byteArrayOf(0)

    fun open(sealed: String, key: PushKey): ByteArray? = try {
        val raw = decode(sealed)
        val salt = raw.copyOfRange(0, 16)
        val idLength = raw[20].toInt() and 0xff
        val senderPublic = raw.copyOfRange(21, 21 + idLength)
        val record = raw.copyOfRange(21 + idLength, raw.size)
        val private = KeyFactory.getInstance("EC")
            .generatePrivate(PKCS8EncodedKeySpec(key.privateKey)) as ECPrivateKey
        val shared = KeyAgreement.getInstance("ECDH").run {
            init(private)
            doPhase(publicKey(senderPublic, private.params), true)
            generateSecret()
        }
        val ikm = hkdf(decode(key.auth), shared, label("WebPush: info") + decode(key.publicKey) + senderPublic, 32)
        val contentKey = hkdf(salt, ikm, label("Content-Encoding: aes128gcm"), 16)
        val nonce = hkdf(salt, ikm, label("Content-Encoding: nonce"), 12)
        val padded = Cipher.getInstance("AES/GCM/NoPadding").run {
            init(Cipher.DECRYPT_MODE, SecretKeySpec(contentKey, "AES"), GCMParameterSpec(128, nonce))
            doFinal(record)
        }
        val end = padded.indexOfLast { it != 0.toByte() }
        if (end < 0 || padded[end] != 2.toByte()) null else padded.copyOfRange(0, end)
    } catch (error: Exception) {
        null
    }

    fun read(keys: PushKeys, data: Map<String, String>): Pair<PushKey, JSONObject>? {
        val key = data["k"]?.let { keys.byId(it) } ?: return null
        val plain = data["e"]?.let { open(it, key) } ?: return null
        return try {
            key to JSONObject(String(plain, Charsets.UTF_8))
        } catch (error: Exception) {
            null
        }
    }
}
