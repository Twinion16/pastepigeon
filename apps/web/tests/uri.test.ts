import { describe, expect, it } from "vitest";

import {
  DEFAULT_HOST_NAME,
  encodePairFragment,
  parsePairFragment,
  parsePairingUri,
} from "../src/lib/uri";

const SAMPLE =
  "pastepigeon://pair?v=1&host=127%2E0%2E0%2E1%3A47823&token=krhN9ngMtpYOy7BCoEggYA&name=Interop%20PC&pk=fowbevxwQDDHkSlenCC715D9iEqWcLXxHaKB5cud2l4";

describe("parsePairingUri", () => {
  it("parses a CLI-generated link with percent-encoded values", () => {
    const uri = parsePairingUri(SAMPLE);
    expect(uri.host).toBe("127.0.0.1:47823");
    expect(uri.hostIp).toBe("127.0.0.1");
    expect(uri.hostPort).toBe(47823);
    expect(uri.token).toBe("krhN9ngMtpYOy7BCoEggYA");
    expect(uri.name).toBe("Interop PC");
    expect(uri.publicKey).toBe("fowbevxwQDDHkSlenCC715D9iEqWcLXxHaKB5cud2l4");
  });

  it("keeps plus signs literal (only %XX is decoded)", () => {
    const uri = parsePairingUri(SAMPLE.replace("name=Interop%20PC", "name=a+b"));
    expect(uri.name).toBe("a+b");
  });

  it("defaults the name when missing, and keeps dot names like Rust", () => {
    const uri = parsePairingUri(SAMPLE.replace("&name=Interop%20PC", ""));
    expect(uri.name).toBe(DEFAULT_HOST_NAME);
    // Rust pairing parser only falls back on empty; ".." is preserved.
    const dotted = parsePairingUri(SAMPLE.replace("Interop%20PC", "%2E%2E"));
    expect(dotted.name).toBe("..");
  });

  it("supports bracketed IPv6 hosts and canonicalises them", () => {
    const uri = parsePairingUri(
      "pastepigeon://pair?v=1&host=%5B%3A%3A1%5D%3A47823&token=krhN9ngMtpYOy7BCoEggYA&pk=fowbevxwQDDHkSlenCC715D9iEqWcLXxHaKB5cud2l4",
    );
    expect(uri.host).toBe("[::1]:47823");
    expect(uri.hostIp).toBe("::1");
    expect(uri.hostPort).toBe(47823);

    const expanded = parsePairingUri(
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=%5BFD00%3A0%3A0%3A1%3A0%3A0%3A0%3AAB%5D%3A47823"),
    );
    expect(expanded.host).toBe("[fd00:0:0:1::ab]:47823");
    expect(expanded.hostIp).toBe("fd00:0:0:1::ab");
    expect(expanded.hostPort).toBe(47823);
  });

  it("accepts VPN and DDNS hostnames and lowercases them like Rust", () => {
    const uri = parsePairingUri(
      SAMPLE.replace(
        "host=127%2E0%2E0%2E1%3A47823",
        "host=My-PC.Tailnet.TS.NET.%3A47823",
      ),
    );
    expect(uri.host).toBe("my-pc.tailnet.ts.net:47823");
    expect(uri.hostIp).toBe("my-pc.tailnet.ts.net");
    expect(uri.hostPort).toBe(47823);
    const local = parsePairingUri(SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=LocalHost%3A80"));
    expect(local.host).toBe("localhost:80");
    expect(local.hostPort).toBe(80);
  });

  it("rejects malformed links exactly like the Rust parser", () => {
    const cases = [
      "https://example.com",
      "pastepigeon://pair?",
      "pastepigeon://pair?v=2&host=1.2.3.4:1&token=krhN9ngMtpYOy7BCoEggYA&pk=fowbevxwQDDHkSlenCC715D9iEqWcLXxHaKB5cud2l4",
      SAMPLE.replace("v=1", "v=9"),
      SAMPLE.replace("v=1&", "v=1&v=1&"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=not-an-address"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=1.2.3.4"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=1.2.3.4%3A99999"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=1.2.3.4%3A0"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=192.168.1%3A47823"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=999.1.1.1%3A47823"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=bad_host.local%3A47823"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=-bad.local%3A47823"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=example.com%2Fpath%3A47823"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=user%40example.com%3A47823"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=exa%20mple.com%3A47823"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=fd00%3A%3A1%3A47823"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=%5Bnot-v6%5D%3A47823"),
      SAMPLE.replace("host=127%2E0%2E0%2E1%3A47823", "host=%5B%3A%3A1%5D"),
      SAMPLE.replace("token=krhN9ngMtpYOy7BCoEggYA", "token=tooshort"),
      SAMPLE.replace("pk=fowbevxwQDDHkSlenCC715D9iEqWcLXxHaKB5cud2l4", "pk=AAAA"),
      SAMPLE.replace("&pk=", "&pk"),
    ];
    for (const bad of cases) {
      expect(() => parsePairingUri(bad)).toThrow(/pastepigeon|length|version|host|token|pk|parameter/);
    }
  });

  it("ignores unknown keys but rejects duplicates of known ones", () => {
    expect(() => parsePairingUri(`${SAMPLE}&future=1`)).not.toThrow();
    expect(() => parsePairingUri(`${SAMPLE}&future=1&future=2`)).not.toThrow();
    expect(() => parsePairingUri(`${SAMPLE}&name=again`)).toThrow(/duplicate/);
  });
});

describe("fragment encoding", () => {
  it("round-trips through #pair= payloads", () => {
    const fragment = `#${encodePairFragment(SAMPLE)}`;
    expect(parsePairFragment(fragment)).toEqual(parsePairingUri(SAMPLE));
  });

  it("rejects non-pairing and malformed fragments", () => {
    expect(() => parsePairFragment("#login=x")).toThrow();
    expect(() => parsePairFragment("pair=")).toThrow();
    expect(() => parsePairFragment("#pair=@@not-base64@@")).toThrow();
  });
});
