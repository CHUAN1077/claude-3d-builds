"""claude3d: an open, agent-agnostic recreation of the Claude 3D Builds workflow.

The package gives any agent a full "Design it / Try it / Build it" loop:
parametric CAD in build123d, software-rendered previews, tipping and fit
checks, beam-theory stress estimates, and STL / 3MF / STEP / template exports.

This is an independent clean-room project. It is not affiliated with, or
endorsed by, Anthropic.
"""

__version__ = "1.0.0"

from .util import ProjectError  # noqa: F401
