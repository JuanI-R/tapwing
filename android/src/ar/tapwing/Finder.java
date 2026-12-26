package ar.tapwing;

import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.InterfaceAddress;
import java.net.NetworkInterface;
import java.net.SocketTimeoutException;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.Set;

/** Finds the PC on the home network. */
final class Finder {
    static final int PORT = 3301;

    static final class Pc {
        final String address;
        /** It proved it knows this tablet, so the pairing can be handed to it. */
        final boolean known;

        Pc(String address, boolean known) {
            this.address = address;
            this.known = known;
        }
    }

    /** Returns null if nobody answers. Prefers the PC that already knows this tablet. */
    static Pc search(String token) {
        byte[] random = new byte[16];
        new SecureRandom().nextBytes(random);
        String question = hex(random);
        Pc other = null;
        try (DatagramSocket s = new DatagramSocket()) {
            s.setBroadcast(true);
            byte[] packet = ("tapwing? " + question).getBytes(StandardCharsets.US_ASCII);
            String proof = token == null ? null : hash(hash(token) + ":" + question);
            for (int attempt = 0; attempt < 3; attempt++) {
                for (InetAddress a : broadcasts()) {
                    try {
                        s.send(new DatagramPacket(packet, packet.length, a, PORT));
                    } catch (Exception noRoute) {
                        // That interface has no way out; the others are tried.
                    }
                }
                long until = System.currentTimeMillis() + 700;
                long left;
                while ((left = until - System.currentTimeMillis()) > 0) {
                    s.setSoTimeout((int) left);
                    DatagramPacket p = new DatagramPacket(new byte[2048], 2048);
                    try {
                        s.receive(p);
                    } catch (SocketTimeoutException timeout) {
                        break;
                    }
                    String[] r = new String(p.getData(), 0, p.getLength(), StandardCharsets.US_ASCII).split(" ");
                    if (!r[0].equals("tapwing!")) continue;
                    String dir = p.getAddress().getHostAddress();
                    for (int i = 1; i < r.length; i++) {
                        if (r[i].equals(proof)) return new Pc(dir, true);
                    }
                    if (other == null) other = new Pc(dir, false);
                }
                if (other != null && token == null) return other;
            }
        } catch (Exception noNetwork) {
            return other;
        }
        return other;
    }

    private static Set<InetAddress> broadcasts() throws Exception {
        Set<InetAddress> r = new LinkedHashSet<>();
        for (NetworkInterface n : Collections.list(NetworkInterface.getNetworkInterfaces())) {
            if (!n.isUp() || n.isLoopback()) continue;
            for (InterfaceAddress a : n.getInterfaceAddresses()) {
                if (a.getBroadcast() != null) r.add(a.getBroadcast());
            }
        }
        r.add(InetAddress.getByName("255.255.255.255"));
        return r;
    }

    private static String hash(String s) throws Exception {
        return hex(MessageDigest.getInstance("SHA-256").digest(s.getBytes(StandardCharsets.US_ASCII)));
    }

    private static String hex(byte[] b) {
        StringBuilder s = new StringBuilder();
        for (byte x : b) s.append(String.format("%02x", x));
        return s.toString();
    }

    private Finder() {}
}
