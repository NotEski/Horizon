#!/usr/bin/env python3
"""What a dedicated server does with the packets of a player lying dead, against vanilla's, seen by a vanilla client.

A vanilla dedicated server and Horizon's (`horizon-client --dedicated --nogui`) each serve a copy of one flat world
vanilla generated first. LocatorBarClient (a player made of vanilla's protocol code) joins as Alice, an operator in
survival with an empty inventory and keep_inventory on, who knows only the oak planks recipe, and opens the editor
of an oak sign beside her (a click on it, SignBlock.useWithoutItem). She then runs /kill on herself and, a few ticks later while her body still
lies there (LivingEntity.tickDeath removes it at its twentieth tick), sends what a client on the death screen can:

- the sign's text, as the sign editor the death screen replaced sends it when it closes (handleSignUpdate);
- an unsigned chat message (handleChat);
- hotbar slot 4 (handleSetCarriedItem);
- a click on her inventory menu (handleContainerClick: a dead player's click changes nothing, the menu is sent again);
- the oak planks recipe placed in her inventory menu (handlePlaceRecipe: nothing to place it with, so a ghost recipe).

Death only stops the handlers behind ServerGamePacketListenerImpl.hasClientLoaded, so vanilla answers each of these.
Alice then respawns (keep_inventory carries her hotbar slot over, ServerPlayer.restoreFrom) and asks whether the sign
holds the text and which hotbar slot she has. Compared: the chat she receives while dead and in the check (the kill's
own messages are not), the player chat, the menu packets while dead (their kind, window and stacks; the state id and
the raw bytes are left out) and the ghost recipe the placement answers with. The inventory menu's slot packets around
the placement are not compared: Horizon sends the whole menu after any placement in it, a living player's too, where
vanilla sends the result slot once for each grid slot cleared.
"""
import json
import sys

try:
    from . import test_locator_bar_parity as locator
except ImportError:
    import test_locator_bar_parity as locator

NAME = 'dead-player-packets-parity'
locator.PROPERTIES = dict(locator.PROPERTIES, gamemode='survival')
SIGN = '1 -60 1'
SETUP = ['gamerule keep_inventory true', 'clear @s', 'tp @s 0.5 -60 0.5 0 0', 'recipe take @s *',
         'recipe give @s minecraft:oak_planks', f'setblock {SIGN} minecraft:oak_sign']
CHECK = [f'execute if data block {SIGN} front_text{{messages:["dead"]}}', 'data get entity @s SelectedItemSlot']


def display_id(transcript):
    """The recipe book's display id of the oak planks recipe, from the last RecipeBookAdd that held it."""
    found = None
    for line in transcript.splitlines():
        if ' menu-wire ' not in line:
            continue
        packet = json.loads(line.split(' menu-wire ', 1)[1])
        for entry in packet.get('entries', []) if packet['kind'] == 'recipes' else []:
            if 'minecraft:oak_planks' in json.dumps(entry['display'].get('result')):
                found = entry['id']
    if found is None:
        raise AssertionError('the oak planks recipe was never added to the recipe book')
    return found


def run(label, server_command, client_command, build, world):
    directory = build / label
    port = locator.server_dir(directory, world)
    out = build / f'{label}.txt'
    out.unlink(missing_ok=True)
    server = locator.Server(server_command, directory, label)
    try:
        server.wait_for(r'Done \(')
        with (build / f'{label}-client.log').open('w') as log:
            client = locator.Client(client_command, port, out, log)
            try:
                for line in ['state on', 'chat on', 'menus on', 'player-chat on', 'step joins', 'join Alice']:
                    client.tell(line)
                server.wait_for(r'Alice joined the game', timeout=120)
                client.wait(server, ['Alice'], 40)
                client.tell('step setup')
                for command in SETUP:
                    client.tell(f'cmd Alice {command}')
                client.tell(f'use-on Alice {SIGN}')
                client.wait(server, ['Alice'], 20)
                client.dump(30)
                recipe = display_id(out.read_text(encoding='utf-8'))
                client.tell('step death')
                client.tell('cmd Alice kill @s')
                client.wait(server, ['Alice'], 2)
                client.tell('step dead')
                for action in [f'sign Alice {SIGN} dead', 'say Alice still here', 'held Alice 4', 'click Alice 0 36']:
                    client.tell(action)
                client.wait(server, ['Alice'], 5)
                client.tell('step recipe')
                client.tell(f'place-recipe Alice 0 {recipe} false')
                client.wait(server, ['Alice'], 5)
                client.tell('step respawn')
                client.tell('respawn Alice')
                client.wait(server, ['Alice'], 20)
                client.tell('step check')
                for command in CHECK:
                    client.tell(f'cmd Alice {command}')
                client.wait(server, ['Alice'], 10)
                client.end()
            finally:
                client.kill()
    finally:
        server.stop()
    if not out.exists():
        raise AssertionError(f'{label}: the client wrote no transcript (see {build}/{label}-client.log)')
    return out.read_text(encoding='utf-8').splitlines()


def shown(lines):
    """Alice's chat and menu packets from her death on; a menu packet without its state id and bytes."""
    kept = []
    for line in lines:
        parts = line.split(' ', 3)
        if len(parts) < 4 or parts[0] != 'Alice' or parts[1] not in ('step=dead', 'step=recipe', 'step=check'):
            continue
        if parts[1] == 'step=recipe':
            # Only the answer to the placement: the grid's slot packets around it differ for a living player too
            # (Horizon sends the whole inventory menu after a placement in it), which is not this harness's subject.
            if parts[2] == 'menu-wire' and json.loads(parts[3])['kind'] == 'ghost':
                packet = json.loads(parts[3])
                packet.pop('wire', None)
                kept.append(f'{parts[1]} menu {json.dumps(packet, sort_keys=True)}')
            continue
        if parts[2] == 'menu-wire' and parts[1] == 'step=dead':
            packet = json.loads(parts[3])
            if packet['kind'] == 'chat':
                continue
            packet.pop('state', None)
            packet.pop('wire', None)
            kept.append(f'{parts[1]} menu {json.dumps(packet, sort_keys=True)}')
        elif parts[2] in ('chat', 'player-chat'):
            kept.append(' '.join(parts[1:]))
    return kept


def check(vanilla):
    """Why vanilla's run is no proof (the script did not run as meant), or None."""
    dead = [line for line in vanilla if line.startswith('step=dead ')]
    if not any('"kind": "content"' in line and '"window": 0' in line for line in dead):
        return 'vanilla sent no inventory menu after the dead click'
    if not any(line.startswith('step=recipe ') and '"kind": "ghost"' in line for line in vanilla):
        return 'vanilla sent no ghost recipe'
    if not any(line.startswith('step=dead player-chat Alice ') for line in dead):
        return 'vanilla relayed no chat message'
    if not any('commands.execute.conditional.pass' in line for line in vanilla):
        return 'the sign did not take the dead player\'s text on vanilla (the body may have been removed first)'
    if not any('commands.data.entity.query' in line and '"4"' in line for line in vanilla):
        return 'vanilla did not keep hotbar slot 4 through the respawn'
    return None


def main():
    binary = sys.argv[sys.argv.index('--binary') + 1] if '--binary' in sys.argv else None
    lock, build, vanilla_server, horizon_server, client = locator.sides(NAME, binary)
    world = locator.generate_world(vanilla_server, build)
    for attempt in range(1, locator.VANILLA_ATTEMPTS + 1):
        vanilla_all = run('vanilla', vanilla_server, client, build, world)
        why = check(shown(vanilla_all))
        if why is None:
            break
        print(f'{NAME}: vanilla run {attempt} of {locator.VANILLA_ATTEMPTS} is no proof ({why})', flush=True)
    else:
        raise AssertionError(f'{why}: the script did not run on vanilla (see {build})')
    horizon_all = run('horizon', horizon_server, client, build, world)
    errors = [l for l in vanilla_all + horizon_all if ' error ' in f' {l} ' or 'disconnected' in l]
    vanilla, horizon = shown(vanilla_all), shown(horizon_all)
    if errors or vanilla != horizon:
        import difflib
        diff = '\n'.join(difflib.unified_diff(vanilla, horizon, 'vanilla', 'horizon', n=1, lineterm=''))
        raise AssertionError(f'{len(errors)} errors, transcripts differ (see {build}/vanilla.txt and horizon.txt):\n'
                             + '\n'.join(errors[:10]) + '\n' + diff[:6000])
    print(f'dead player packets: {len(vanilla)} lines identical')


if __name__ == '__main__':
    try:
        main()
    except AssertionError as error:
        sys.exit(f'{NAME}: {error}')
