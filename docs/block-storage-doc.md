# Dedicated Block Storage for tile-server

## Problem

The tile-server's p2p block router (PUT /p2p/block/{cid}) failed with
"write blocks/<cid>.partial: No such file or directory (os error 2)" because
the default blocks_dir is a relative path ("blocks") and the systemd service
runs with no WorkingDirectory set — so the process looks for /blocks, which
does not exist and cannot be created without root.

## Solution

Give the tile-server its own persistent block store under the user's
state directory and wire it in via the P2P_BLOCKS_DIR environment variable
(already supported by tile-server/src/lib.rs):

    mkdir -p /home/mdupont/.local/state/tile-server/blocks

systemd unit (/etc/systemd/system/tile-server.service) gained one line:

    Environment=P2P_BLOCKS_DIR=/home/mdupont/.local/state/tile-server/blocks

then:

    sudo systemctl daemon-reload
    sudo systemctl restart tile-server.service

## Result

The pastebin entry bafkreigbhk26rakpneymglhy5ppfvmgeulott6qnpa2jwbxk6z4uisspza
(20261219_043742_untitled_gbhk26rakpne.txt, 1654 bytes — the ERDFA sheaf
metadata post with DASL addr 0xda513333a28e8814, sheaf 1,18,37 H/raw p=1
T3 Spoke B6 T_2) is now stored and retrievable:

    curl -X PUT --data-binary "@spool-file" \
      http://127.0.0.1:8860/p2p/block/bafkreigbhk26...
    # {"block":"bafkreigbhk26...","bytes":1654,
    #  "path":"/home/mdupont/.local/state/tile-server/blocks/bafkreigbhk26..."}

    curl http://127.0.0.1:8860/p2p/block/bafkreigbhk26...
    # returns the full post text (verified byte-identical to the spool file)

The shmem side also has the object with a version tree:

    zos-plugin shmem edit bafkreigbhk26... <content>   # version 1
    zos-plugin shmem tree  bafkreigbhk26... v1         # head=1, 1 node

## Related work in this session

- Side panels on /tiles, /actions, /tiles/tasks (GET /api/side-panel[/{section}]).
- Agent-logs verb: GET /api/zos/agent-logs?task=<id> (agent log directories
  from plan_links.rs LinksConfig surfaced through the ZOS verb table).
- All 49 workspace tests pass.
