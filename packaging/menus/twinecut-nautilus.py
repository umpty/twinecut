import subprocess

from gi.repository import GObject, Nautilus


class Twinecut(GObject.GObject, Nautilus.MenuProvider):
    def get_file_items(self, *arguments):
        # Older versions give the window as well, in front of the files.
        paths = [file.get_location().get_path() for file in arguments[-1]]
        if not paths or None in paths:
            return []
        item = Nautilus.MenuItem(name="Twinecut::pack", label="Pack with twinecut")
        item.connect("activate", self.pack, paths)
        return [item]

    def pack(self, _, paths):
        subprocess.Popen(["twinecut-window", "--pack", *paths], start_new_session=True)
