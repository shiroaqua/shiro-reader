package com.shiroaqua.shiroreader

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class MainActivityExternalUrlTest {
  @Test
  fun allowsAndNormalizesSafeHttpHttpsAndMailtoUrls() {
    assertEquals(
      "https://example.com/docs?q=1#top",
      MainActivity.normalizeExternalUrl("  https://example.com/docs?q=1#top  ")
    )
    assertEquals(
      "https://example.com:8443/path",
      MainActivity.normalizeExternalUrl("HTTPS://example.com:8443/path")
    )
    assertEquals(
      "http://[::1]:8080/health",
      MainActivity.normalizeExternalUrl("HTTP://[::1]:8080/health")
    )
    assertEquals(
      "mailto:reader@example.com",
      MainActivity.normalizeExternalUrl("MAILTO:reader@example.com")
    )
    assertEquals(
      "mailto:reader@example.com?subject=Hello%20World",
      MainActivity.normalizeExternalUrl("mailto:reader@example.com?subject=Hello%20World")
    )
    assertEquals(
      "https://example.com/%E4%B8%AD%E6%96%87",
      MainActivity.normalizeExternalUrl("https://example.com/%E4%B8%AD%E6%96%87")
    )
  }

  @Test
  fun rejectsDisallowedSchemesIntentUrisAndOpaqueHttp() {
    val disallowed = listOf(
      "",
      "   ",
      "javascript:alert(1)",
      "data:text/html,<script>1</script>",
      "file:///etc/passwd",
      "content://com.android.providers.downloads/document/1",
      "intent://example.com/#Intent;scheme=https;package=com.evil;end",
      "android-app://com.shiroaqua.shiroreader",
      "tel:+1234567890",
      "sms:+1234567890",
      "blob:https://example.com/1234",
      "shiro-cover://localhost/book/1",
      "shiro-font://localhost/font/1",
      "http:example.com",
      "https:/example.com",
      "https://",
      "https:///path"
    )
    for (candidate in disallowed) {
      assertNull("expected null for $candidate", MainActivity.normalizeExternalUrl(candidate))
    }
  }

  @Test
  fun rejectsAuthoritySpoofingInvalidPortsAndMalformedMailto() {
    val spoofingAndMalformed = listOf(
      "https://trusted.com@evil.example/login",
      "https://user:pass@evil.example/",
      "https://@example.com/",
      "https://example.com:0/",
      "https://example.com:65536/",
      "https://example.com:99999/",
      "mailto:",
      "mailto:#fragment-only",
      "mailto:?subject=NoRecipient",
      "mailto://evil.example/path",
      "mailto:not-an-email",
      "mailto:@example.com",
      "mailto:reader@",
      "mailto:a@@example.com",
      "mailto:%20@example.com"
    )
    for (candidate in spoofingAndMalformed) {
      assertNull("expected null for $candidate", MainActivity.normalizeExternalUrl(candidate))
    }
  }

  @Test
  fun rejectsControlCharactersBidiSpoofingPercentEncodedInjectionsAndOversizedUrls() {
    val unsafeInputs = listOf(
      "https://example.com/\nfoo",
      "https://example.com/\rfoo",
      "https://example.com/\u0000foo",
      "https://example.com/\u202Eevil",
      "https://example.com/%00",
      "https://example.com/%0d%0aSet-Cookie:x",
      "https://example.com/%E2%80%AEevil",
      "https://example.com/%C0%AFetc",
      "https://example.com/%ZZ",
      "https://example.com/%2",
      "mailto:victim@example.com%0D%0Abcc:attacker@evil.example",
      "mailto:victim@example.com?subject=Hi%0Abcc:attacker@evil.example",
      "mailto:a@b.com\" /a \"\\\\attacker\\share",
      "mailto:a@b.com<script>",
      "mailto:a@b.com`cmd`",
      "https://example.com/" + "a".repeat(4100)
    )
    for (candidate in unsafeInputs) {
      assertNull("expected null for $candidate", MainActivity.normalizeExternalUrl(candidate))
    }
  }
}
